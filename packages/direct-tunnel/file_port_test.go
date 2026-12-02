package tunnel

import (
	"context"
	"encoding/binary"
	"fmt"
	"io"
	"net"
	"slices"
	"testing"
	"time"
)

func TestFileUploadForwardingRoles(t *testing.T) {
	for _, tc := range []struct {
		name     string
		role     Role
		mobile   bool
		explicit []uint16
		want     bool
	}{
		{"host receiver", RoleHost, false, nil, true},
		{"mobile source", RoleSource, true, nil, true},
		{"legacy source listeners", RoleSource, false, nil, false},
		{"restricted host", RoleHost, false, []uint16{48011}, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			cfg := Config{Role: tc.role, ClientID: string(tc.role), EphemeralFilePort: tc.mobile, TCPPorts: tc.explicit,
				Lease: Lease{LeaseID: "test", Ticket: "test", SourceClientID: "source", HostClientID: "host", TransportKey: encodeBase64URL(make([]byte, 32))}}
			if err := cfg.normalize(); err != nil {
				t.Fatal(err)
			}
			if got := slices.Contains(cfg.TCPPorts, FileTransferPort); got != tc.want {
				t.Fatalf("remote target permission = %v", got)
			}
		})
	}
}

func TestPrivateFileTransferTarget(t *testing.T) {
	cfg := Config{
		Role: RoleHost, ClientID: "host", PrivateCompanion: true, PrivateFileTransferPort: 49248,
		Lease: Lease{LeaseID: "test", Ticket: "test", SourceClientID: "source", HostClientID: "host",
			TransportKey: encodeBase64URL(make([]byte, 32))},
	}
	if err := cfg.normalize(); err != nil {
		t.Fatal(err)
	}
	if cfg.forwardTCPPort(FileTransferPort) != 49248 ||
		cfg.forwardTCPPort(companionPort) != privateCompanionPort ||
		cfg.forwardTCPPort(47989) != 47989 {
		t.Fatal("private file mapping must only remap the virtual file transfer port")
	}
	for _, change := range []func(*Config){
		func(c *Config) { c.Role, c.ClientID = RoleSource, "source" },
		func(c *Config) { c.ForwardHost = "::1" },
		func(c *Config) { c.TCPPorts = []uint16{companionPort} },
		func(c *Config) { c.TCPPorts = []uint16{companionPort, FileTransferPort, c.PrivateFileTransferPort} },
		func(c *Config) { c.PrivateFileTransferPort = privateCompanionPort },
		func(c *Config) { c.PrivateFileTransferPort = 47989 },
	} {
		invalid := cfg
		change(&invalid)
		if invalid.normalize() == nil {
			t.Fatalf("allowed invalid private file mapping: role=%s address=%s target=%d virtual=%v",
				invalid.Role, invalid.ForwardHost, invalid.PrivateFileTransferPort, invalid.TCPPorts)
		}
	}
}

type connectedFixtureUDP struct {
	*net.UDPConn
	peer *net.UDPAddr
}

func (c connectedFixtureUDP) Write(p []byte) (int, error) { return c.WriteToUDP(p, c.peer) }

func TestFileTransferAcrossAuthenticatedQUIC(t *testing.T) {
	for _, sourceSupports := range []bool{true, false} {
		t.Run(fmt.Sprintf("source_supports=%t", sourceSupports), func(t *testing.T) {
			ctx, cancel := context.WithTimeout(context.Background(), 8*time.Second)
			defer cancel()
			local := &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1)}
			sourceUDP, err := net.ListenUDP("udp4", local)
			if err != nil {
				t.Fatal(err)
			}
			defer sourceUDP.Close()
			hostUDP, err := net.ListenUDP("udp4", local)
			if err != nil {
				t.Fatal(err)
			}
			defer hostUDP.Close()
			proxyUDP, err := net.ListenUDP("udp4", local)
			if err != nil {
				t.Fatal(err)
			}
			udpPort := uint16(proxyUDP.LocalAddr().(*net.UDPAddr).Port)
			proxyUDP.Close()
			privateReceiver, err := net.ListenTCP("tcp4", &net.TCPAddr{IP: local.IP})
			if err != nil {
				t.Fatal(err)
			}
			defer privateReceiver.Close()
			privatePort := uint16(privateReceiver.Addr().(*net.TCPAddr).Port)
			deadline, _ := ctx.Deadline()
			_ = privateReceiver.SetDeadline(deadline)

			secret := make([]byte, 32)
			lease := Lease{LeaseID: "reverse-fixture", Ticket: "test", SourceClientID: "source", HostClientID: "host", TransportKey: encodeBase64URL(secret)}
			fingerprint := make(chan string, 1)
			discover := func(ctx context.Context, cfg Config, cert *ephemeralCertificate) (*rendezvousResult, error) {
				local, remote := hostUDP, sourceUDP
				var pin string
				if cfg.Role == RoleHost {
					pin = cert.fingerprint
					fingerprint <- pin
				} else {
					local, remote = sourceUDP, hostUDP
					select {
					case pin = <-fingerprint:
					case <-ctx.Done():
						return nil, ctx.Err()
					}
				}
				peer := remote.LocalAddr().(*net.UDPAddr)
				return &rendezvousResult{socket: &iceSocket{Conn: connectedFixtureUDP{local, peer}, peer: peer, media: make(chan []byte, 8)},
					peer: peer, hostCertFingerprint: pin, transportKey: secret}, nil
			}
			type result struct {
				session *Session
				err     error
			}
			hostResult := make(chan result, 1)
			go func() {
				session, err := startWithRendezvous(ctx, Config{Lease: lease, ClientID: "host", Role: RoleHost,
					PrivateFileTransferPort: privatePort,
					ReverseFileTransfer:     true, TCPPorts: []uint16{FileTransferPort}, UDPPorts: []uint16{udpPort}}, discover)
				hostResult <- result{session, err}
			}()
			source, err := startWithRendezvous(ctx, Config{Lease: lease, ClientID: "source", Role: RoleSource,
				ReverseFileTransfer: sourceSupports, EphemeralFilePort: true,
				TCPPorts: []uint16{FileTransferPort}, UDPPorts: []uint16{udpPort}}, discover)
			host := <-hostResult
			if host.session != nil {
				defer host.session.Close()
			}
			if source != nil {
				defer source.Close()
			}
			if err != nil || host.err != nil {
				t.Fatalf("start source: %v, host: %v", err, host.err)
			}
			verify := func(writer, reader net.Conn, value string) {
				t.Helper()
				if _, err := io.WriteString(writer, value); err != nil {
					t.Fatal(err)
				}
				data := make([]byte, len(value))
				if _, err := io.ReadFull(reader, data); err != nil || string(data) != value {
					t.Fatalf("received %q, err %v", data, err)
				}
			}
			upload, err := net.DialTimeout("tcp4", fmt.Sprintf("127.0.0.1:%d", source.FileTransferLocalPort()), time.Second)
			if err != nil {
				t.Fatal(err)
			}
			defer upload.Close()
			_ = upload.SetDeadline(deadline)
			private, err := privateReceiver.AcceptTCP()
			if err != nil {
				t.Fatal(err)
			}
			defer private.Close()
			_ = private.SetDeadline(deadline)
			verify(upload, private, "file sent to private receiver")
			verify(private, upload, "saved ACK from Host receiver")

			port := host.session.FileTransferLocalPort()
			if (port != 0) != sourceSupports {
				t.Fatalf("negotiated reverse port = %d", port)
			}
			if !sourceSupports {
				return
			}
			receiver, err := net.ListenTCP("tcp4", &net.TCPAddr{IP: net.IPv4(127, 0, 0, 1), Port: int(FileTransferPort)})
			if err != nil {
				t.Skipf("receiver port is already occupied; run in a separate network namespace: %v", err)
			}
			defer receiver.Close()
			_ = receiver.SetDeadline(deadline)

			outgoing, err := net.DialTimeout("tcp4", fmt.Sprintf("127.0.0.1:%d", port), time.Second)
			if err != nil {
				t.Fatal(err)
			}
			defer outgoing.Close()
			incoming, err := receiver.AcceptTCP()
			if err != nil {
				t.Fatal(err)
			}
			defer incoming.Close()
			_ = outgoing.SetDeadline(deadline)
			_ = incoming.SetDeadline(deadline)
			verify(outgoing, incoming, "file sent from Windows")
			verify(incoming, outgoing, "saved ACK from Android receiver")

			probe, err := host.session.connection.OpenStreamSync(ctx)
			if err != nil {
				t.Fatal(err)
			}
			defer probe.Close()
			_ = probe.SetDeadline(deadline)
			header := []byte{'P', 'T', 1, 0, 0}
			binary.BigEndian.PutUint16(header[3:5], 48011)
			if _, err := probe.Write(header); err != nil {
				t.Fatal(err)
			}
			if _, err := probe.Read(make([]byte, 1)); err == nil {
				t.Fatal("source accepted a reverse request for a non-file port")
			} else if timeout, ok := err.(net.Error); ok && timeout.Timeout() {
				t.Fatal("source did not actively reject the non-file port")
			}
		})
	}
}

func TestMobileUploadDoesNotBindIncomingFilePort(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	s := &Session{cfg: Config{ListenHost: "127.0.0.1", TCPPorts: []uint16{FileTransferPort}, EphemeralFilePort: true}, cancel: cancel, done: make(chan struct{})}
	defer s.Close()
	if err := s.startSourceTCP(ctx); err != nil {
		t.Fatal(err)
	}
	if port := s.FileTransferLocalPort(); port <= 0 || port == int(FileTransferPort) {
		t.Fatalf("unexpected local file endpoint %d", port)
	}
}
