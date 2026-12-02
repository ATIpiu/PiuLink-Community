package tunnel

import (
	"context"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"net"
	"sync"
	"syscall"
	"time"

	quic "github.com/quic-go/quic-go"
)

const (
	tcpStreamHeaderSize = 5
	tcpSetupTimeout     = 5 * time.Second
)

type sourceUDPProxy struct {
	connection *net.UDPConn
	clientMu   sync.RWMutex
	client     *net.UDPAddr
}

func (s *Session) startForwarders(ctx context.Context) error {
	if s.cfg.Role == RoleSource {
		if err := s.startSourceTCP(ctx); err != nil {
			return err
		}
		if s.reverseFileTransfer {
			s.acceptRemoteTCP(ctx, []uint16{FileTransferPort})
		}
		return s.startSourceUDP(ctx)
	}
	s.acceptRemoteTCP(ctx, s.cfg.TCPPorts)
	if s.reverseFileTransfer {
		listener, err := net.Listen("tcp", net.JoinHostPort(s.cfg.ListenHost, "0"))
		if err != nil {
			return fmt.Errorf("listen for reverse file transfers: %w", err)
		}
		s.fileTransferPort = listener.Addr().(*net.TCPAddr).Port
		s.addCloser(listener)
		go s.acceptLocalTCP(ctx, listener, FileTransferPort)
	}
	return s.startHostUDP(ctx)
}

func (s *Session) startSourceTCP(ctx context.Context) error {
	listeners := make([]net.Listener, 0, len(s.cfg.TCPPorts))
	for _, port := range s.cfg.TCPPorts {
		localPort := port
		if port == FileTransferPort && s.cfg.EphemeralFilePort {
			// Android's incoming receiver already owns wildcard :48012. Allocate on
			// this session's loopback address while keeping the QUIC target fixed.
			localPort = 0
		}
		listenAddress := net.JoinHostPort(s.cfg.ListenHost, fmt.Sprint(localPort))
		listener, err := net.Listen("tcp", listenAddress)
		if err == nil && localPort == 0 && listener.Addr().(*net.TCPAddr).Port == int(FileTransferPort) {
			// The incoming service may start later. Hold its port until the
			// replacement listener has been allocated so it cannot be picked twice.
			reserved := listener
			listener, err = net.Listen("tcp", listenAddress)
			_ = reserved.Close()
		}
		if err != nil {
			for _, opened := range listeners {
				_ = opened.Close()
			}
			return fmt.Errorf("listen on local TCP port %d: %w", port, err)
		}
		if port == FileTransferPort {
			s.fileTransferPort = listener.Addr().(*net.TCPAddr).Port
		}
		listeners = append(listeners, listener)
		s.addCloser(listener)
		go s.acceptLocalTCP(ctx, listener, port)
	}
	return nil
}

func (s *Session) acceptLocalTCP(ctx context.Context, listener net.Listener, port uint16) {
	for {
		local, err := listener.Accept()
		if err != nil {
			if ctx.Err() == nil && !errors.Is(err, net.ErrClosed) {
				s.fail(fmt.Errorf("accept local TCP port %d: %w", port, err))
			}
			return
		}
		go s.forwardLocalTCP(ctx, local, port)
	}
}

func (s *Session) forwardLocalTCP(ctx context.Context, local net.Conn, port uint16) {
	defer local.Close()
	setup, cancel := context.WithTimeout(ctx, tcpSetupTimeout)
	defer cancel()
	stream, err := s.connection.OpenStreamSync(setup)
	if err != nil {
		return
	}
	s.tcpStreams.Add(1)
	header := []byte{'P', 'T', 1, 0, 0}
	binary.BigEndian.PutUint16(header[3:5], port)
	deadline, _ := setup.Deadline()
	_ = stream.SetWriteDeadline(deadline)
	if _, err = stream.Write(header); err != nil {
		stream.CancelRead(streamError)
		stream.CancelWrite(streamError)
		return
	}
	_ = stream.SetWriteDeadline(time.Time{})
	cancel()
	proxyTCP(ctx, local, stream)
}

func (s *Session) acceptRemoteTCP(ctx context.Context, ports []uint16) {
	allowed := make(map[uint16]struct{}, len(ports))
	for _, port := range ports {
		allowed[port] = struct{}{}
	}
	go func() {
		for {
			stream, err := s.connection.AcceptStream(ctx)
			if err != nil {
				return
			}
			go s.forwardRemoteTCP(ctx, stream, allowed)
		}
	}()
}

func (s *Session) forwardRemoteTCP(ctx context.Context, stream *quic.Stream, allowed map[uint16]struct{}) {
	setup, cancel := context.WithTimeout(ctx, tcpSetupTimeout)
	defer cancel()
	deadline, _ := setup.Deadline()
	_ = stream.SetReadDeadline(deadline)
	header := make([]byte, tcpStreamHeaderSize)
	if _, err := io.ReadFull(stream, header); err != nil ||
		header[0] != 'P' || header[1] != 'T' || header[2] != 1 {
		stream.CancelRead(streamError)
		stream.CancelWrite(streamError)
		return
	}
	port := binary.BigEndian.Uint16(header[3:5])
	if _, ok := allowed[port]; !ok {
		stream.CancelRead(streamError)
		stream.CancelWrite(streamError)
		return
	}
	var dialer net.Dialer
	target, err := dialer.DialContext(setup, "tcp", net.JoinHostPort(s.cfg.ForwardHost, fmt.Sprint(s.cfg.forwardTCPPort(port))))
	if err != nil {
		stream.CancelRead(streamError)
		stream.CancelWrite(streamError)
		return
	}
	_ = stream.SetReadDeadline(time.Time{})
	cancel()
	s.tcpStreams.Add(1)
	defer target.Close()
	proxyTCP(ctx, target, stream)
}

func proxyTCP(ctx context.Context, tcpConnection net.Conn, stream *quic.Stream) {
	abort := func() {
		_ = tcpConnection.Close()
		stream.CancelRead(streamError)
		stream.CancelWrite(streamError)
	}
	stop := context.AfterFunc(ctx, abort)
	defer stop()
	done := make(chan error, 2)
	go func() {
		_, err := io.Copy(stream, tcpConnection)
		if err == nil {
			err = stream.Close()
		}
		done <- err
	}()
	go func() {
		_, err := io.Copy(tcpConnection, stream)
		if tcp, ok := tcpConnection.(*net.TCPConn); ok && err == nil {
			err = tcp.CloseWrite()
		}
		done <- err
	}()
	if err := <-done; err != nil {
		abort()
	}
	<-done
}

func (s *Session) startSourceUDP(ctx context.Context) error {
	proxies := make(map[uint16]*sourceUDPProxy, len(s.cfg.UDPPorts))
	for _, port := range s.cfg.UDPPorts {
		address, err := net.ResolveUDPAddr("udp", net.JoinHostPort(s.cfg.ListenHost, fmt.Sprint(port)))
		if err != nil {
			return err
		}
		connection, err := net.ListenUDP("udp", address)
		if err != nil {
			return fmt.Errorf("listen on local UDP port %d: %w", port, err)
		}
		_ = connection.SetReadBuffer(4 << 20)
		_ = connection.SetWriteBuffer(4 << 20)
		proxy := &sourceUDPProxy{connection: connection}
		proxies[port] = proxy
		s.addCloser(connection)
		go s.readSourceUDP(ctx, port, proxy)
	}
	s.raw.setHandler(func(port uint16, payload []byte) {
		proxy := proxies[port]
		if proxy == nil {
			return
		}
		proxy.clientMu.RLock()
		client := proxy.client
		proxy.clientMu.RUnlock()
		if client != nil {
			_, _ = proxy.connection.WriteToUDP(payload, client)
		}
	})
	return nil
}

func (s *Session) readSourceUDP(ctx context.Context, port uint16, proxy *sourceUDPProxy) {
	buffer := make([]byte, 65535)
	for {
		n, client, err := proxy.connection.ReadFromUDP(buffer)
		if err != nil {
			return
		}
		proxy.clientMu.Lock()
		proxy.client = client
		proxy.clientMu.Unlock()
		if err := s.raw.send(port, buffer[:n]); err != nil && ctx.Err() != nil {
			return
		}
	}
}

func (s *Session) startHostUDP(ctx context.Context) error {
	connections := make(map[uint16]*net.UDPConn, len(s.cfg.UDPPorts))
	for _, port := range s.cfg.UDPPorts {
		target, err := net.ResolveUDPAddr("udp", net.JoinHostPort(s.cfg.ForwardHost, fmt.Sprint(port)))
		if err != nil {
			return err
		}
		connection, err := net.DialUDP("udp", nil, target)
		if err != nil {
			return fmt.Errorf("open Host UDP forward for port %d: %w", port, err)
		}
		_ = connection.SetReadBuffer(4 << 20)
		_ = connection.SetWriteBuffer(4 << 20)
		connections[port] = connection
		s.addCloser(connection)
		go s.readHostUDP(ctx, port, connection)
	}
	s.raw.setHandler(func(port uint16, payload []byte) {
		if connection := connections[port]; connection != nil {
			_, _ = connection.Write(payload)
		}
	})
	return nil
}

func (s *Session) readHostUDP(ctx context.Context, port uint16, connection *net.UDPConn) {
	buffer := make([]byte, 65535)
	for {
		n, err := connection.Read(buffer)
		if err != nil {
			// The per-session receiver may not exist yet when an early
			// ping arrives. A connected UDP socket remains usable after
			// receiving ICMP port-unreachable from the local Host.
			if ctx.Err() == nil && (errors.Is(err, syscall.ECONNREFUSED) || errors.Is(err, syscall.ECONNRESET)) {
				continue
			}
			return
		}
		if err := s.raw.send(port, buffer[:n]); err != nil && ctx.Err() != nil {
			return
		}
	}
}
