package tunnel

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"sync"
	"testing"
	"time"

	quic "github.com/quic-go/quic-go"
)

// TestRustClientNativeInteropFixture is driven by the Windows client's ignored
// native_ice_quic_interop test. It uses the existing Go Host wire protocol with
// local ephemeral endpoints and does not initiate a real device session.
func TestRustClientNativeInteropFixture(t *testing.T) {
	if os.Getenv("PIULINK_RUST_INTEROP_FIXTURE") != "1" {
		t.Skip("requires the native Windows test peer")
	}
	const leaseID = "8e8c6ab5578a440691af4974066c019"
	const ticketSource = "rust-source-fixture"
	const ticketHost = "go-host-fixture"
	key := make([]byte, 32)
	for i := range key {
		key[i] = byte(17 + i)
	}
	var mu sync.Mutex
	var peers [2]*description
	signal := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		var request struct {
			ID   string      `json:"id"`
			Info description `json:"info"`
		}
		if r.Method != http.MethodPost || r.URL.Path != "/piulink/v2/exchange" ||
			json.NewDecoder(http.MaxBytesReader(w, r.Body, 8192)).Decode(&request) != nil || request.ID != leaseID {
			w.WriteHeader(http.StatusBadRequest)
			return
		}
		role := 0
		switch r.Header.Get("Authorization") {
		case "Bearer " + ticketSource:
		case "Bearer " + ticketHost:
			role = 1
		default:
			w.WriteHeader(http.StatusForbidden)
			return
		}
		mu.Lock()
		defer mu.Unlock()
		peers[role] = &request.Info
		peer := peers[1-role]
		if peer == nil {
			w.WriteHeader(http.StatusNoContent)
			return
		}
		w.Header().Set("Content-Type", "application/json")
		_ = json.NewEncoder(w).Encode(peer)
	}))
	defer signal.Close()
	fmt.Printf("PIULINK_INTEROP_ENDPOINT=%s/piulink/\n", signal.URL)

	cfg := Config{
		Lease: Lease{
			LeaseID: leaseID, Ticket: ticketHost, TransportKey: encodeBase64URL(key),
			SourceClientID: "source", HostClientID: "host",
		},
		Role: RoleHost, ClientID: "host", ReverseFileTransfer: true,
	}
	ctx, cancel := context.WithTimeout(context.Background(), 35*time.Second)
	defer cancel()
	cert, err := createEphemeralCertificate(time.Now())
	if err != nil {
		t.Fatal(err)
	}
	ice := directICEConfig(nil)
	ice.Urls = nil
	path, err := rendezvousOn(ctx, cfg, cert, ice, signal.URL+"/piulink/v2/exchange")
	if err != nil {
		t.Fatal(err)
	}
	defer path.socket.Close()
	transport := &quic.Transport{Conn: path.socket, ConnectionIDLength: 8}
	defer transport.Close()
	listener, err := transport.Listen(serverTLSConfig(cert), &quic.Config{HandshakeIdleTimeout: 8 * time.Second})
	if err != nil {
		t.Fatal(err)
	}
	defer listener.Close()
	connection, err := listener.Accept(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer connection.CloseWithError(0, "fixture complete")
	accepted, err := authenticateConnection(ctx, connection, cfg, key, cert.fingerprint)
	if err != nil || !accepted {
		t.Fatalf("authenticate and negotiate reverse file transfer: %v", err)
	}

	// Check application TCP headers and reverse file capability without listening
	// on any of the production application's loopback ports.
	stream, err := connection.AcceptStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer stream.Close()
	if err = stream.SetDeadline(time.Now().Add(8 * time.Second)); err != nil {
		t.Fatal(err)
	}
	fromClient := make([]byte, 9)
	if _, err = io.ReadFull(stream, fromClient); err != nil || string(fromClient) != "PT\x01\xbb\x8cPING" {
		t.Fatalf("incompatible TCP tunnel header: %v", err)
	}

	raw, err := newRawTunnel(ctx, path.socket, key, leaseID, RoleHost, []uint16{47998})
	if err != nil {
		t.Fatal(err)
	}
	defer raw.close()
	received := make(chan []byte, 1)
	raw.setHandler(func(port uint16, value []byte) {
		if port != 47998 {
			return
		}
		select {
		case received <- value:
		default:
		}
	})
	if _, err = stream.Write([]byte("PONG")); err != nil {
		t.Fatal(err)
	}
	var payload []byte
	select {
	case payload = <-received:
	case <-ctx.Done():
		t.Fatal("source UDP proof did not arrive")
	}
	if len(payload) != 7600 || payload[0] != 82 || payload[len(payload)-1] != 82 {
		t.Fatal("incompatible UDP media fragments")
	}
	if err = raw.send(47998, payload); err != nil {
		t.Fatal(err)
	}
	fromClient = make([]byte, 4)
	if _, err = io.ReadFull(stream, fromClient); err != nil || string(fromClient) != "DONE" {
		t.Fatalf("Rust did not confirm reverse UDP reassembly: %v", err)
	}
}
