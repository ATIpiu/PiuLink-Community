package tunnel

import (
	"context"
	"encoding/binary"
	"errors"
	"io"
	"net"
	"syscall"
	"testing"
	"time"

	quic "github.com/quic-go/quic-go"
)

func testQUICPair(t *testing.T) (*quic.Conn, *quic.Conn) {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	certificate, err := createEphemeralCertificate(time.Now())
	if err != nil {
		t.Fatal(err)
	}
	listener, err := quic.ListenAddr("127.0.0.1:0", serverTLSConfig(certificate), nil)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = listener.Close() })
	client, err := quic.DialAddr(ctx, listener.Addr().String(), clientTLSConfig(certificate.fingerprint), nil)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = client.CloseWithError(0, "test done") })
	server, err := listener.Accept(ctx)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = server.CloseWithError(0, "test done") })
	return client, server
}

func TestPrivateCompanionRemapsOnlyTheHostVirtualPort(t *testing.T) {
	lease := Lease{
		LeaseID: "test", Ticket: "test", SourceClientID: "source", HostClientID: "host",
		TransportKey: encodeBase64URL(make([]byte, 32)),
	}
	for _, test := range []struct {
		name string
		cfg  Config
		ok   bool
		want uint16
	}{
		{"default", Config{Role: RoleHost, ClientID: "host"}, true, companionPort},
		{"private host", Config{Role: RoleHost, ClientID: "host", PrivateCompanion: true}, true, privateCompanionPort},
		{"private source", Config{Role: RoleSource, ClientID: "source", PrivateCompanion: true}, false, 0},
		{"different target", Config{Role: RoleHost, ClientID: "host", PrivateCompanion: true, ForwardHost: "::1"}, false, 0},
		{"raw private port", Config{Role: RoleHost, ClientID: "host", PrivateCompanion: true, TCPPorts: []uint16{companionPort, privateCompanionPort}}, false, 0},
		{"missing companion", Config{Role: RoleHost, ClientID: "host", PrivateCompanion: true, TCPPorts: []uint16{47984}}, false, 0},
	} {
		t.Run(test.name, func(t *testing.T) {
			test.cfg.Lease = lease
			if err := test.cfg.normalize(); (err == nil) != test.ok {
				t.Fatalf("normalize = %v", err)
			}
			if test.ok && (test.cfg.forwardTCPPort(companionPort) != test.want || test.cfg.forwardTCPPort(47984) != 47984) {
				t.Fatal("unexpected Host forwarding target")
			}
		})
	}
}

func TestPrivateCompanionForwardingAndTunnelTeardown(t *testing.T) {
	receiver, err := net.ListenTCP("tcp4", &net.TCPAddr{IP: net.IPv4(127, 0, 0, 1), Port: int(privateCompanionPort)})
	if err != nil {
		t.Skipf("private companion fixture is already in use: %v", err)
	}
	defer receiver.Close()
	client, host := testQUICPair(t)
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	deadline, _ := ctx.Deadline()
	_ = receiver.SetDeadline(deadline)
	session := &Session{cfg: Config{ForwardHost: "127.0.0.1", PrivateCompanion: true}, connection: host}
	session.acceptRemoteTCP(ctx, []uint16{companionPort})

	open := func(port uint16, payload string) *quic.Stream {
		t.Helper()
		stream, err := client.OpenStreamSync(ctx)
		if err != nil {
			t.Fatal(err)
		}
		_ = stream.SetDeadline(deadline)
		header := []byte{'P', 'T', 1, 0, 0}
		binary.BigEndian.PutUint16(header[3:5], port)
		if _, err := stream.Write(append(header, payload...)); err != nil {
			t.Fatal(err)
		}
		return stream
	}

	unlisted := open(privateCompanionPort, "rejected")
	var rejected *quic.StreamError
	if _, err := unlisted.Read(make([]byte, 1)); !errors.As(err, &rejected) {
		t.Fatalf("private port directly requested over QUIC: %v", err)
	}

	stream := open(companionPort, "fixture request")
	if err := stream.Close(); err != nil {
		t.Fatal(err)
	}
	destination, err := receiver.AcceptTCP()
	if err != nil {
		t.Fatal(err)
	}
	defer destination.Close()
	_ = destination.SetDeadline(deadline)
	if payload, err := io.ReadAll(destination); string(payload) != "fixture request" || err != nil {
		t.Fatalf("forwarded %q, error %v", payload, err)
	}
	if _, err := io.WriteString(destination, "fixture response"); err != nil {
		t.Fatal(err)
	}
	if err := destination.CloseWrite(); err != nil {
		t.Fatal(err)
	}
	if response, err := io.ReadAll(stream); string(response) != "fixture response" || err != nil {
		t.Fatalf("response %q, error %v", response, err)
	}

	_ = open(companionPort, "idle")
	idle, err := receiver.AcceptTCP()
	if err != nil {
		t.Fatal(err)
	}
	defer idle.Close()
	_ = idle.SetDeadline(deadline)
	data := make([]byte, 4)
	if _, err := io.ReadFull(idle, data); err != nil || string(data) != "idle" {
		t.Fatalf("idle connection not forwarded: %v", err)
	}
	cancel()
	_ = idle.SetReadDeadline(time.Now().Add(time.Second))
	if _, err := idle.Read(data); !errors.Is(err, io.EOF) {
		t.Fatalf("idle companion socket survived tunnel cancellation: %v", err)
	}
}

func TestTunnelAuthenticationDeadlineIncludesPartialFrame(t *testing.T) {
	client, host := testQUICPair(t)
	ctx, cancel := context.WithTimeout(context.Background(), 150*time.Millisecond)
	defer cancel()
	stream, err := client.OpenStreamSync(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := stream.Write([]byte{0}); err != nil {
		t.Fatal(err)
	}
	result := make(chan error, 1)
	go func() {
		_, err := authenticateConnection(ctx, host, Config{Role: RoleHost}, nil, "")
		result <- err
	}()
	select {
	case err := <-result:
		var timeout net.Error
		if !errors.Is(err, context.DeadlineExceeded) && !(errors.As(err, &timeout) && timeout.Timeout()) {
			t.Fatalf("unexpected partial-frame error: %v", err)
		}
	case <-time.After(time.Second):
		t.Fatal("authentication exceeded its startup deadline")
	}
}

func TestTunnelForwardingHeaderDeadline(t *testing.T) {
	client, host := testQUICPair(t)
	ctx, cancel := context.WithTimeout(context.Background(), 150*time.Millisecond)
	defer cancel()
	session := &Session{connection: host}
	session.acceptRemoteTCP(ctx, []uint16{companionPort})
	stream, err := client.OpenStreamSync(ctx)
	if err != nil {
		t.Fatal(err)
	}
	_ = stream.SetReadDeadline(time.Now().Add(time.Second))
	if _, err := stream.Write([]byte{'P', 'T'}); err != nil {
		t.Fatal(err)
	}
	var rejected *quic.StreamError
	if _, err := stream.Read(make([]byte, 1)); !errors.As(err, &rejected) {
		t.Fatalf("partial header did not trigger stream cancellation: %v", err)
	}
}

func TestHostUDPForwarderRecoversWhenTheLocalStreamOpensLate(t *testing.T) {
	listen := func(address *net.UDPAddr) *net.UDPConn {
		t.Helper()
		socket, err := net.ListenUDP("udp4", address)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { _ = socket.Close() })
		return socket
	}
	loopback := &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1)}
	unopened := listen(loopback)
	targetAddress := unopened.LocalAddr().(*net.UDPAddr)
	_ = unopened.Close()
	forward, err := net.DialUDP("udp4", nil, targetAddress)
	if err != nil {
		t.Fatal(err)
	}
	defer forward.Close()
	_ = forward.SetReadDeadline(time.Now().Add(time.Second))
	if _, err := forward.Write([]byte("probe")); err != nil {
		t.Fatal(err)
	}
	if _, err := forward.Read(make([]byte, 1)); !errors.Is(err, syscall.ECONNREFUSED) && !errors.Is(err, syscall.ECONNRESET) {
		t.Skipf("this UDP stack did not report an unopened loopback port: %v", err)
	}
	_ = forward.SetReadDeadline(time.Time{})

	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	key := make([]byte, 32)
	port := uint16(targetAddress.Port)
	wireOut, wireIn := listen(loopback), listen(loopback)
	sink := &iceSocket{Conn: connectedFixtureUDP{wireOut, wireIn.LocalAddr().(*net.UDPAddr)}}
	hostRaw, err := newRawTunnel(ctx, sink, key, "late-host fixture", RoleHost, []uint16{port})
	if err != nil {
		t.Fatal(err)
	}
	sourceRaw, err := newRawTunnel(ctx, &iceSocket{}, key, "late-host fixture", RoleSource, []uint16{port})
	if err != nil {
		t.Fatal(err)
	}
	session := &Session{raw: hostRaw}
	go session.readHostUDP(ctx, port, forward)
	if _, err := forward.Write([]byte("early ping")); err != nil {
		t.Fatal(err)
	}
	// Let the kernel deliver the ICMP result before the stub starts listening.
	time.Sleep(20 * time.Millisecond)
	hostGame := listen(targetAddress)
	if _, err := hostGame.WriteToUDP([]byte("late video"), forward.LocalAddr().(*net.UDPAddr)); err != nil {
		t.Fatal(err)
	}
	_ = wireIn.SetReadDeadline(time.Now().Add(time.Second))
	packet := make([]byte, 1024)
	n, _, err := wireIn.ReadFromUDP(packet)
	if err != nil {
		t.Fatal(err)
	}
	if gotPort, got, ok := sourceRaw.openPacket(packet[:n]); !ok || gotPort != port || string(got) != "late video" {
		t.Fatalf("wrong forwarded UDP packet: %d %q %t", gotPort, got, ok)
	}
}
