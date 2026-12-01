package tunnel

import (
	"context"
	"slices"
	"testing"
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
