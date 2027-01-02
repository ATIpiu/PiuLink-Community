package main

import (
	"bufio"
	"context"
	"crypto/subtle"
	"encoding/json"
	"errors"
	"io"
	"log"
	"net"
	"os"
	"strings"
	"sync"
	"sync/atomic"
	"time"
)

const (
	tcpRelayHandshakeTimeout = 10 * time.Second
	tcpRelayPairTimeout      = 20 * time.Second
	tcpRelayMaxHandshakeLine = 2048
	tcpRelayMaxPendingRooms  = 2048
	tcpRelayMaxPerPeer       = 64
	tcpRelayWriteTimeout     = 15 * time.Second
)

type tcpRelayHello struct {
	Version     int    `json:"v"`
	LeaseID     string `json:"leaseId"`
	Ticket      string `json:"ticket"`
	Role        string `json:"role"`
	Fingerprint string `json:"fingerprint,omitempty"`
}

type tcpRelayAck struct {
	OK              bool   `json:"ok"`
	PeerFingerprint string `json:"peerFingerprint,omitempty"`
	Error           string `json:"error,omitempty"`
}

type tcpRelayWaiter struct {
	conn        net.Conn
	reader      *bufio.Reader
	ticket      string
	role        string
	fingerprint string
	ready       chan tcpRelayPairResult
	checked     chan error
}

type tcpRelayPairResult struct {
	done <-chan struct{}
	err  error
}

// tcpRelayServer pairs host and source TCP connections by leaseId+ticket
// and bridges them full-duplex so PiuLink tunnels can bypass ISP UDP QoS throttling.
type tcpRelayServer struct {
	mu          sync.Mutex
	waiting     map[string]*tcpRelayWaiter
	activeConns atomic.Int64
	byPeer      map[string]int
}

func newTCPRelayServer() *tcpRelayServer {
	return &tcpRelayServer{
		waiting: make(map[string]*tcpRelayWaiter),
		byPeer:  make(map[string]int),
	}
}

func tcpRelayListenAddr() string {
	return strings.TrimSpace(os.Getenv("PIULINK_TCP_RELAY_ADDR"))
}

func (s *tcpRelayServer) serve(ctx context.Context, ln net.Listener) error {
	go func() {
		<-ctx.Done()
		_ = ln.Close()
	}()
	for {
		conn, err := ln.Accept()
		if err != nil {
			if ctx.Err() != nil || errors.Is(err, net.ErrClosed) {
				return nil
			}
			return err
		}
		if tc, ok := conn.(*net.TCPConn); ok {
			_ = tc.SetNoDelay(true)
			_ = tc.SetKeepAlive(true)
			_ = tc.SetKeepAlivePeriod(30 * time.Second)
		}
		go s.handleConn(ctx, conn)
	}
}

func writeTCPRelayAck(conn net.Conn, ack tcpRelayAck) error {
	raw, err := json.Marshal(ack)
	if err != nil {
		return err
	}
	raw = append(raw, '\n')
	_ = conn.SetWriteDeadline(time.Now().Add(5 * time.Second))
	_, err = conn.Write(raw)
	_ = conn.SetWriteDeadline(time.Time{})
	return err
}

func (s *tcpRelayServer) handleConn(ctx context.Context, conn net.Conn) {
	defer conn.Close()
	host, _, _ := net.SplitHostPort(conn.RemoteAddr().String())
	peer := normalizePeerKey(host)
	s.mu.Lock()
	if s.byPeer[peer] >= tcpRelayMaxPerPeer || s.activeConns.Load() >= 2*tcpRelayMaxPendingRooms {
		s.mu.Unlock()
		return
	}
	s.byPeer[peer]++
	s.activeConns.Add(1)
	s.mu.Unlock()
	defer func() {
		s.mu.Lock()
		s.byPeer[peer]--
		if s.byPeer[peer] == 0 {
			delete(s.byPeer, peer)
		}
		s.activeConns.Add(-1)
		s.mu.Unlock()
	}()
	stop := context.AfterFunc(ctx, func() { _ = conn.Close() })
	defer stop()

	_ = conn.SetReadDeadline(time.Now().Add(tcpRelayHandshakeTimeout))
	br := bufio.NewReaderSize(conn, tcpRelayMaxHandshakeLine)
	line, err := br.ReadSlice('\n')
	_ = conn.SetReadDeadline(time.Time{})
	if err != nil || len(line) > tcpRelayMaxHandshakeLine {
		_ = writeTCPRelayAck(conn, tcpRelayAck{OK: false, Error: "invalid handshake"})
		return
	}

	var hello tcpRelayHello
	if err := json.Unmarshal(line, &hello); err != nil {
		_ = writeTCPRelayAck(conn, tcpRelayAck{OK: false, Error: "malformed handshake"})
		return
	}
	hello.LeaseID = strings.TrimSpace(hello.LeaseID)
	hello.Role = strings.ToLower(strings.TrimSpace(hello.Role))
	hello.Fingerprint = strings.TrimSpace(hello.Fingerprint)

	if hello.Version != 1 || !uuid.MatchString(hello.LeaseID) || len(hello.Ticket) < 16 || len(hello.Ticket) > 256 {
		_ = writeTCPRelayAck(conn, tcpRelayAck{OK: false, Error: "invalid lease or ticket"})
		return
	}
	if hello.Role != "host" && hello.Role != "source" {
		_ = writeTCPRelayAck(conn, tcpRelayAck{OK: false, Error: "invalid role"})
		return
	}

	s.mu.Lock()
	existing, ok := s.waiting[hello.LeaseID]
	if ok {
		if existing.role == hello.Role {
			s.mu.Unlock()
			_ = writeTCPRelayAck(conn, tcpRelayAck{OK: false, Error: "duplicate role"})
			return
		}
		if subtle.ConstantTimeCompare([]byte(existing.ticket), []byte(hello.Ticket)) != 1 {
			s.mu.Unlock()
			_ = writeTCPRelayAck(conn, tcpRelayAck{OK: false, Error: "ticket mismatch"})
			return
		}
		delete(s.waiting, hello.LeaseID)
		s.mu.Unlock()

		// Interrupt the pending peek, then take exclusive ownership of the reader.
		_ = existing.conn.SetReadDeadline(time.Now())
		err := <-existing.checked
		_ = existing.conn.SetReadDeadline(time.Time{})
		if err != nil {
			_ = writeTCPRelayAck(conn, tcpRelayAck{Error: "peer disconnected"})
			return
		}
		if err := writeTCPRelayAck(existing.conn, tcpRelayAck{OK: true, PeerFingerprint: hello.Fingerprint}); err != nil {
			existing.ready <- tcpRelayPairResult{err: err}
			return
		}
		if err := writeTCPRelayAck(conn, tcpRelayAck{OK: true, PeerFingerprint: existing.fingerprint}); err != nil {
			existing.ready <- tcpRelayPairResult{err: err}
			return
		}
		bridgeDone := make(chan struct{})
		defer close(bridgeDone)
		existing.ready <- tcpRelayPairResult{
			done: bridgeDone,
		}
		bridgeBidirectional(ctx, conn, br, existing.conn, existing.reader)
		return
	}

	if len(s.waiting) >= tcpRelayMaxPendingRooms {
		s.mu.Unlock()
		_ = writeTCPRelayAck(conn, tcpRelayAck{OK: false, Error: "relay busy"})
		return
	}

	waiter := &tcpRelayWaiter{
		conn:        conn,
		reader:      br,
		ticket:      hello.Ticket,
		role:        hello.Role,
		fingerprint: hello.Fingerprint,
		ready:       make(chan tcpRelayPairResult, 1),
		checked:     make(chan error, 1),
	}
	deadline := time.Now().Add(tcpRelayPairTimeout)
	_ = conn.SetReadDeadline(deadline)
	s.waiting[hello.LeaseID] = waiter
	s.mu.Unlock()

	// Preserve pipelined application data. EOF frees the room immediately.
	_, err = br.Peek(1)
	var netErr net.Error
	if errors.As(err, &netErr) && netErr.Timeout() {
		err = nil
	}
	waiter.checked <- err
	if err != nil || !time.Now().Before(deadline) {
		s.mu.Lock()
		owned := s.waiting[hello.LeaseID] == waiter
		if owned {
			delete(s.waiting, hello.LeaseID)
		}
		s.mu.Unlock()
		if err != nil {
			return
		}
		if owned {
			_ = writeTCPRelayAck(conn, tcpRelayAck{Error: "peer wait timeout"})
			return
		}
	}
	timer := time.NewTimer(time.Until(deadline))
	defer timer.Stop()
	select {
	case <-timer.C:
		s.mu.Lock()
		owned := s.waiting[hello.LeaseID] == waiter
		if owned {
			delete(s.waiting, hello.LeaseID)
		}
		s.mu.Unlock()
		if owned {
			_ = writeTCPRelayAck(conn, tcpRelayAck{Error: "peer wait timeout"})
			return
		}
	case <-ctx.Done():
		s.mu.Lock()
		if s.waiting[hello.LeaseID] == waiter {
			delete(s.waiting, hello.LeaseID)
		}
		s.mu.Unlock()
		return
	case res := <-waiter.ready:
		if res.err == nil {
			<-res.done
		}
		return
	}
	// A match claimed the room just as the timer fired. Only the matcher writes ACKs.
	if res := <-waiter.ready; res.err == nil {
		<-res.done
	}
}

type relayWriter struct{ conn net.Conn }

func (w relayWriter) Write(data []byte) (int, error) {
	if err := w.conn.SetWriteDeadline(time.Now().Add(tcpRelayWriteTimeout)); err != nil {
		return 0, err
	}
	return w.conn.Write(data)
}

func bridgeBidirectional(ctx context.Context, a net.Conn, ra *bufio.Reader, b net.Conn, rb *bufio.Reader) {
	done := make(chan struct{}, 2)
	go func() {
		_, _ = io.Copy(relayWriter{b}, ra)
		if tc, ok := b.(*net.TCPConn); ok {
			_ = tc.CloseWrite()
		}
		done <- struct{}{}
	}()
	go func() {
		_, _ = io.Copy(relayWriter{a}, rb)
		if tc, ok := a.(*net.TCPConn); ok {
			_ = tc.CloseWrite()
		}
		done <- struct{}{}
	}()

	select {
	case <-done:
		// Wait briefly for the reverse direction to flush before tearing down both sockets.
		select {
		case <-done:
		case <-time.After(1 * time.Second):
		case <-ctx.Done():
		}
	case <-ctx.Done():
	}
	_ = a.Close()
	_ = b.Close()
}

func startOptionalTCPRelay(ctx context.Context) (net.Listener, error) {
	addr := tcpRelayListenAddr()
	if addr == "" {
		return nil, nil
	}
	ln, err := net.Listen("tcp", addr)
	if err != nil {
		return nil, err
	}
	srv := newTCPRelayServer()
	log.Printf("optional TCP anti-QoS relay listening on %s", ln.Addr().String())
	go func() {
		if err := srv.serve(ctx, ln); err != nil {
			log.Printf("tcp relay stopped with error: %v", err)
		}
	}()
	return ln, nil
}
