package main

import (
	"bufio"
	"context"
	"encoding/json"
	"io"
	"net"
	"testing"
	"time"
)

func TestTCPRelayPairsHostAndSourceBidirectionally(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()

	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatalf("listen: %v", err)
	}
	defer ln.Close()

	srv := newTCPRelayServer()
	go func() { _ = srv.serve(ctx, ln) }()

	leaseID := "11111111-2222-3333-4444-555555555555"
	ticket := "0123456789abcdef0123456789abcdef"

	hostConn, err := net.DialTimeout("tcp", ln.Addr().String(), 3*time.Second)
	if err != nil {
		t.Fatalf("dial host: %v", err)
	}
	defer hostConn.Close()

	srcConn, err := net.DialTimeout("tcp", ln.Addr().String(), 3*time.Second)
	if err != nil {
		t.Fatalf("dial source: %v", err)
	}
	defer srcConn.Close()

	sendHello := func(c net.Conn, h tcpRelayHello) {
		raw, _ := json.Marshal(h)
		raw = append(raw, '\n')
		if _, err := c.Write(raw); err != nil {
			t.Fatalf("write hello: %v", err)
		}
	}

	sendHello(hostConn, tcpRelayHello{
		Version:     1,
		LeaseID:     leaseID,
		Ticket:      ticket,
		Role:        "host",
		Fingerprint: "HOSTFP1234",
	})
	sendHello(srcConn, tcpRelayHello{
		Version: 1,
		LeaseID: leaseID,
		Ticket:  ticket,
		Role:    "source",
	})

	readAck := func(c net.Conn) (*bufio.Reader, tcpRelayAck) {
		_ = c.SetReadDeadline(time.Now().Add(3 * time.Second))
		br := bufio.NewReader(c)
		line, err := br.ReadBytes('\n')
		_ = c.SetReadDeadline(time.Time{})
		if err != nil {
			t.Fatalf("read ack: %v", err)
		}
		var ack tcpRelayAck
		if err := json.Unmarshal(line, &ack); err != nil {
			t.Fatalf("unmarshal ack: %v", err)
		}
		return br, ack
	}

	hostR, hostAck := readAck(hostConn)
	srcR, srcAck := readAck(srcConn)
	if !hostAck.OK || !srcAck.OK {
		t.Fatalf("expected ok acks, got host=%+v src=%+v", hostAck, srcAck)
	}
	if srcAck.PeerFingerprint != "HOSTFP1234" {
		t.Fatalf("expected source to learn host fingerprint, got %q", srcAck.PeerFingerprint)
	}

	// Bidirectional data transfer check.
	msgA := []byte("hello-from-source-over-tcp-relay")
	if _, err := srcConn.Write(msgA); err != nil {
		t.Fatalf("src write: %v", err)
	}
	bufA := make([]byte, len(msgA))
	if _, err := io.ReadFull(hostR, bufA); err != nil {
		t.Fatalf("host read: %v", err)
	}
	if string(bufA) != string(msgA) {
		t.Fatalf("mismatch A: got %q", string(bufA))
	}

	msgB := []byte("reply-from-host-over-tcp-relay")
	if _, err := hostConn.Write(msgB); err != nil {
		t.Fatalf("host write: %v", err)
	}
	bufB := make([]byte, len(msgB))
	if _, err := io.ReadFull(srcR, bufB); err != nil {
		t.Fatalf("src read: %v", err)
	}
	if string(bufB) != string(msgB) {
		t.Fatalf("mismatch B: got %q", string(bufB))
	}
}

func TestTCPRelayRejectsTicketMismatch(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()

	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatalf("listen: %v", err)
	}
	defer ln.Close()

	srv := newTCPRelayServer()
	go func() { _ = srv.serve(ctx, ln) }()

	leaseID := "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"
	c1, _ := net.DialTimeout("tcp", ln.Addr().String(), 3*time.Second)
	defer c1.Close()
	c2, _ := net.DialTimeout("tcp", ln.Addr().String(), 3*time.Second)
	defer c2.Close()

	raw1, _ := json.Marshal(tcpRelayHello{Version: 1, LeaseID: leaseID, Ticket: "aaaaaaaaaaaaaaaaaaaa", Role: "host"})
	_, _ = c1.Write(append(raw1, '\n'))
	time.Sleep(30 * time.Millisecond)

	raw2, _ := json.Marshal(tcpRelayHello{Version: 1, LeaseID: leaseID, Ticket: "bbbbbbbbbbbbbbbbbbbb", Role: "source"})
	_, _ = c2.Write(append(raw2, '\n'))

	line, err := bufio.NewReader(c2).ReadBytes('\n')
	if err != nil {
		t.Fatalf("read error ack: %v", err)
	}
	var ack tcpRelayAck
	_ = json.Unmarshal(line, &ack)
	if ack.OK || ack.Error != "ticket mismatch" {
		t.Fatalf("expected ticket mismatch, got %+v", ack)
	}
}
