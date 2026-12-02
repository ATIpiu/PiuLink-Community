package tunnel

import (
	"encoding/base64"
	"errors"
	"fmt"
	"net"
	"net/url"
	"slices"
	"strings"
	"time"

	"github.com/pion/transport/v5"
)

const (
	FileTransferPort     uint16 = 48012
	companionPort        uint16 = 48011
	privateCompanionPort uint16 = 48013
	RoleSource           Role   = "source"
	RoleHost             Role   = "host"
)

var (
	DefaultTCPPorts = []uint16{47984, 47989, 48010, companionPort}
	DefaultUDPPorts = []uint16{47998, 47999, 48000, 48010}
)

type Role string

// Lease is the authenticated HTTPS response used to establish one short-lived
// direct path. TransportKey must never be logged or persisted.
type Lease struct {
	ServiceBase    string    `json:"serviceBase,omitempty"`
	LeaseID        string    `json:"leaseId"`
	Ticket         string    `json:"ticket"`
	TransportKey   string    `json:"transportKey"`
	SourceClientID string    `json:"sourceClientId"`
	HostClientID   string    `json:"hostClientId"`
	ExpiresAt      time.Time `json:"expiresAt"`
}

const DefaultService = "https://atipiu.org:8443/piulink/"

func ServiceBase(value string) (string, error) {
	if value == "" {
		return DefaultService, nil
	}
	u, err := url.Parse(value)
	if err != nil || u.Scheme != "https" || u.Hostname() == "" || u.User != nil || u.EscapedPath() != "/piulink/" || strings.ContainsAny(value, "\\#?") {
		return "", errors.New("invalid HTTPS invitation service")
	}
	return u.String(), nil
}

type Config struct {
	ICENetwork              transport.Net `json:"-"`
	ICEInterface            string        `json:"-"`
	Lease                   Lease
	ClientID                string
	Role                    Role
	ListenHost              string
	ForwardHost             string
	PrivateCompanion        bool
	PrivateFileTransferPort uint16
	EphemeralFilePort       bool `json:"-"`
	ReverseFileTransfer     bool `json:"-"`
	TCPPorts                []uint16
	UDPPorts                []uint16
	StartupTimeout          time.Duration
	IdleTimeout             time.Duration
}

func (c *Config) normalize() error {
	if c.ListenHost == "" {
		c.ListenHost = "127.0.0.1"
	}
	if c.ForwardHost == "" {
		c.ForwardHost = "127.0.0.1"
	}
	if len(c.TCPPorts) == 0 {
		c.TCPPorts = append([]uint16(nil), DefaultTCPPorts...)
		if c.Role == RoleHost || c.EphemeralFilePort {
			c.TCPPorts = append(c.TCPPorts, FileTransferPort)
		}
	}
	if len(c.UDPPorts) == 0 {
		c.UDPPorts = append([]uint16(nil), DefaultUDPPorts...)
	}
	if c.StartupTimeout <= 0 {
		c.StartupTimeout = 24 * time.Second
		if c.ICENetwork != nil && c.ICEInterface != "" {
			// HTTPS signaling still uses the VPN. Budget for it separately
			// from the short UDP connectivity checks on the physical network.
			c.StartupTimeout = 18 * time.Second
		}
	}
	if c.IdleTimeout <= 0 {
		c.IdleTimeout = 45 * time.Second
	}
	if c.Role != RoleSource && c.Role != RoleHost {
		return errors.New("role must be source or host")
	}
	if c.Lease.LeaseID == "" || c.Lease.Ticket == "" || c.ClientID == "" {
		return errors.New("lease ID, ticket, and client ID are required")
	}
	if !c.Lease.ExpiresAt.IsZero() && !c.Lease.ExpiresAt.After(time.Now()) {
		return errors.New("connection lease has expired")
	}
	expectedID := c.Lease.SourceClientID
	if c.Role == RoleHost {
		expectedID = c.Lease.HostClientID
	}
	if c.ClientID != expectedID {
		return errors.New("client ID does not match the lease role")
	}
	key, err := decodeBase64URL(c.Lease.TransportKey)
	if err != nil || len(key) != 32 {
		return errors.New("transport key must be a 32-byte base64url value")
	}
	if !net.ParseIP(c.ListenHost).IsLoopback() || !net.ParseIP(c.ForwardHost).IsLoopback() {
		return errors.New("endpoint adapters must bind to loopback")
	}
	if err := validatePorts(c.TCPPorts); err != nil {
		return fmt.Errorf("TCP ports: %w", err)
	}
	if err := validatePorts(c.UDPPorts); err != nil {
		return fmt.Errorf("UDP ports: %w", err)
	}
	if c.PrivateCompanion {
		if c.Role != RoleHost || c.ForwardHost != "127.0.0.1" {
			return errors.New("private companion forwarding requires the local IPv4 Host")
		}
		if !slices.Contains(c.TCPPorts, companionPort) || slices.Contains(c.TCPPorts, privateCompanionPort) {
			return errors.New("private companion forwarding requires virtual TCP port 48011 and excludes 48013")
		}
	}
	if c.PrivateFileTransferPort != 0 {
		if c.Role != RoleHost || c.ForwardHost != "127.0.0.1" {
			return errors.New("private file forwarding requires the local IPv4 Host")
		}
		if !slices.Contains(c.TCPPorts, FileTransferPort) || c.PrivateFileTransferPort < 1024 ||
			c.PrivateFileTransferPort == privateCompanionPort || slices.Contains(c.TCPPorts, c.PrivateFileTransferPort) ||
			slices.Contains(DefaultTCPPorts, c.PrivateFileTransferPort) {
			return errors.New("private file forwarding requires virtual TCP port 48012 and a distinct local endpoint")
		}
	}
	return nil
}

func (c Config) forwardTCPPort(port uint16) uint16 {
	if c.PrivateCompanion && port == companionPort {
		return privateCompanionPort
	}
	if c.PrivateFileTransferPort != 0 && port == FileTransferPort {
		return c.PrivateFileTransferPort
	}
	return port
}

func (c Config) peerClientID() string {
	if c.Role == RoleSource {
		return c.Lease.HostClientID
	}
	return c.Lease.SourceClientID
}

func validatePorts(ports []uint16) error {
	seen := make(map[uint16]struct{}, len(ports))
	for _, port := range ports {
		if port == 0 {
			return errors.New("port 0 is not allowed")
		}
		if _, exists := seen[port]; exists {
			return fmt.Errorf("duplicate port %d", port)
		}
		seen[port] = struct{}{}
	}
	return nil
}

func decodeBase64URL(value string) ([]byte, error) {
	return base64.RawURLEncoding.DecodeString(value)
}

func encodeBase64URL(value []byte) string {
	return base64.RawURLEncoding.EncodeToString(value)
}
