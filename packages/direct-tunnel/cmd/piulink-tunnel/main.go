package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"os/signal"
	"slices"
	"syscall"
	"time"

	"github.com/atipiu/piulink/packages/tunnel"
	"github.com/atipiu/piulink/packages/tunnel/updates"
	"github.com/pion/ice/v4"
)

type inputConfig struct {
	Lease                   tunnel.Lease `json:"lease"`
	ClientID                string       `json:"clientId"`
	Role                    tunnel.Role  `json:"role"`
	ListenHost              string       `json:"listenHost,omitempty"`
	ForwardHost             string       `json:"forwardHost,omitempty"`
	PrivateCompanion        bool         `json:"privateCompanion,omitempty"`
	PrivateFileTransferPort uint16       `json:"privateFileTransferPort,omitempty"`
	EphemeralFilePort       bool         `json:"ephemeralFilePort,omitempty"`
	TCPPorts                []uint16     `json:"tcpPorts,omitempty"`
	UDPPorts                []uint16     `json:"udpPorts,omitempty"`
	ReverseFileTransfer     bool         `json:"reverseFileTransfer,omitempty"`
}

type event struct {
	Type             string        `json:"type"`
	Reason           string        `json:"reason,omitempty"`
	Message          string        `json:"message,omitempty"`
	Peer             string        `json:"peer,omitempty"`
	FileTransferPort int           `json:"fileTransferPort,omitempty"`
	Stats            *tunnel.Stats `json:"stats,omitempty"`
}

func main() {
	if err := run(); err != nil {
		writeEvent(event{Type: "error", Reason: failureReason(err), Message: err.Error()})
		os.Exit(1)
	}
}

func failureReason(err error) string {
	var networkError net.Error
	if errors.Is(err, context.DeadlineExceeded) || (errors.As(err, &networkError) && networkError.Timeout()) {
		return "timeout"
	}
	if errors.Is(err, ice.ErrNoCandidatePairs) || errors.Is(err, ice.ErrCanceledByCaller) {
		return "unreachable"
	}
	return "unknown"
}

func run() error {
	if len(os.Args) > 1 && os.Args[1] == "update" {
		args := os.Args[2:]
		if len(args) == 3 && args[0] == "check" {
			r, e := updates.Check(args[1], args[2])
			if e != nil {
				return e
			}
			return json.NewEncoder(os.Stdout).Encode(r)
		}
		if len(args) == 5 && args[0] == "prepare" {
			r, e := updates.Prepare(args[1], args[2], args[3], args[4])
			if e != nil {
				return e
			}
			return json.NewEncoder(os.Stdout).Encode(r)
		}
		if len(args) == 7 && args[0] == "prepare-confirmed" {
			r, e := updates.PrepareConfirmed(args[1], args[2], args[3], args[4], args[5], args[6])
			if e != nil {
				return e
			}
			return json.NewEncoder(os.Stdout).Encode(r)
		}
		return errors.New("usage: update check CHANNEL INSTALLED | update prepare CHANNEL INSTALLED CACHE BASE | update prepare-confirmed CHANNEL INSTALLED CACHE BASE VERSION SHA256")
	}
	decoder := json.NewDecoder(io.LimitReader(os.Stdin, 64<<10))
	decoder.DisallowUnknownFields()
	var input inputConfig
	if err := decoder.Decode(&input); err != nil {
		return fmt.Errorf("read tunnel configuration from stdin: %w", err)
	}
	if input.EphemeralFilePort && (input.Role != tunnel.RoleSource ||
		len(input.TCPPorts) > 0 && !slices.Contains(input.TCPPorts, tunnel.FileTransferPort)) {
		return errors.New("ephemeral file forwarding requires virtual TCP port 48012 on the source")
	}
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	// The parent owns stdin. Closing it also tears down pending ICE checks.
	go func() { _, _ = io.Copy(io.Discard, os.Stdin); stop() }()
	session, err := tunnel.Start(ctx, tunnel.Config{
		Lease: input.Lease, ClientID: input.ClientID, Role: input.Role,
		ListenHost: input.ListenHost, ForwardHost: input.ForwardHost,
		PrivateCompanion: input.PrivateCompanion, PrivateFileTransferPort: input.PrivateFileTransferPort,
		EphemeralFilePort: input.EphemeralFilePort,
		TCPPorts:          input.TCPPorts, UDPPorts: input.UDPPorts,
		ReverseFileTransfer: input.ReverseFileTransfer,
	})
	if err != nil {
		if ctx.Err() != nil {
			return nil
		}
		return err
	}
	defer session.Close()
	writeEvent(event{Type: "ready", Peer: session.PeerAddress(), FileTransferPort: session.FileTransferLocalPort()})

	wait := make(chan error, 1)
	go func() { wait <- session.Wait() }()
	ticker := time.NewTicker(10 * time.Second)
	defer ticker.Stop()
	for {
		select {
		case <-ctx.Done():
			return nil
		case err := <-wait:
			if err == nil || errors.Is(err, context.Canceled) {
				return nil
			}
			return err
		case <-ticker.C:
			stats := session.Stats()
			writeEvent(event{Type: "stats", Stats: &stats})
		}
	}
}

func writeEvent(value event) {
	payload, err := json.Marshal(value)
	if err == nil {
		_, _ = os.Stdout.Write(append(payload, '\n'))
	}
}
