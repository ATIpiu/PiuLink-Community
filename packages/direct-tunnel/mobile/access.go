package mobile

import (
	"bytes"
	"context"
	"crypto/sha256"
	"crypto/tls"
	"crypto/x509"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"strings"
	"time"
)

// DeviceSigner is implemented by the platform keystore. The streaming RSA
// certificate and the device access signing key have separate lifetimes.
type DeviceSigner interface {
	PublicKey() ([]byte, error)
	Sign(transcript []byte) ([]byte, error)
}

type AccessGrant struct {
	Status      string
	Method      string
	Certificate []byte
	Permit      string
}

func fingerprint(b []byte) string { return fmt.Sprintf("%X", sha256.Sum256(b)) }
func validPin(s string) bool {
	_, err := hex.DecodeString(s)
	return len(s) == 64 && err == nil && strings.ToUpper(s) == s
}

func CertificatePin(der []byte) (string, error) {
	cert, err := x509.ParseCertificate(der)
	if err != nil {
		return "", errors.New("invalid saved Host certificate")
	}
	return fingerprint(cert.RawSubjectPublicKeyInfo), nil
}

// Compare this first-contact value on the actual Host before sending a proof.
func ReadAccessPin(host string) (string, error) {
	c, err := net.DialTimeout("tcp", net.JoinHostPort(host, "48011"), 3*time.Second)
	if err != nil {
		return "", err
	}
	defer c.Close()
	c.SetDeadline(time.Now().Add(3 * time.Second))
	if _, err = c.Write([]byte{2}); err != nil {
		return "", err
	}
	var p [64]byte
	if _, err = io.ReadFull(c, p[:]); err != nil {
		return "", err
	}
	if !validPin(string(p[:])) {
		return "", errors.New("invalid Host key")
	}
	return string(p[:]), nil
}

func pinnedTLS(pin string, certPEM, keyPEM []byte) (*tls.Config, error) {
	if !validPin(pin) {
		return nil, errors.New("missing verified Host key")
	}
	cert, err := tls.X509KeyPair(certPEM, keyPEM)
	if err != nil {
		return nil, errors.New("invalid streaming identity")
	}
	return &tls.Config{Certificates: []tls.Certificate{cert}, MinVersion: tls.VersionTLS12,
		// The Host uses a self-signed certificate. Verify its exact SPKI here.
		InsecureSkipVerify: true, VerifyConnection: func(s tls.ConnectionState) error {
			if len(s.PeerCertificates) == 0 || fingerprint(s.PeerCertificates[0].RawSubjectPublicKeyInfo) != pin {
				return errors.New("Host identity changed")
			}
			return nil
		}}, nil
}

func readAccessMessage(r io.Reader, result any) error {
	var length uint32
	if err := binary.Read(r, binary.BigEndian, &length); err != nil {
		return err
	}
	if length == 0 || length > 4096 {
		return errors.New("invalid access message length")
	}
	data := make([]byte, length)
	defer clear(data)
	if _, err := io.ReadFull(r, data); err != nil {
		return err
	}
	return json.Unmarshal(data, result)
}

func AuthorizeDevice(host, pin string, certPEM, keyPEM []byte, signer DeviceSigner, name, password, secret string, once bool) (*AccessGrant, error) {
	return authorizeAt(net.JoinHostPort(host, "48011"), pin, certPEM, keyPEM, signer, name, password, secret, once)
}

func sameApprovalSubnet(local, peer net.IP, interfaces []net.Addr) bool {
	source, target := local.To4(), peer.To4()
	if source == nil || target == nil || source[0] != 192 || source[1] != 168 || target[0] != 192 || target[1] != 168 {
		return false
	}
	for _, addr := range interfaces {
		network, ok := addr.(*net.IPNet)
		if ok && network.IP.Equal(source) && network.Contains(target) {
			if bits, size := network.Mask.Size(); bits > 0 && size == 32 {
				return true
			}
		}
	}
	return false
}

func localApprovalRoute(socket net.Conn) bool {
	local, ok := socket.LocalAddr().(*net.TCPAddr)
	peer, peerOK := socket.RemoteAddr().(*net.TCPAddr)
	if !ok || !peerOK {
		return false
	}
	interfaces, err := net.InterfaceAddrs()
	return err == nil && sameApprovalSubnet(local.IP, peer.IP, interfaces)
}

func authorizeAt(address, pin string, certPEM, keyPEM []byte, signer DeviceSigner, name, password, secret string, once bool) (*AccessGrant, error) {
	config, err := pinnedTLS(pin, certPEM, keyPEM)
	if err != nil {
		return nil, err
	}
	var invite []byte
	if secret != "" {
		if !validPin(secret) {
			return nil, errors.New("invalid device invitation")
		}
		invite, _ = hex.DecodeString(secret)
		defer clear(invite)
	}
	socket, err := net.DialTimeout("tcp", address, 5*time.Second)
	if err != nil {
		return nil, err
	}
	defer socket.Close()
	once = once || (password == "" && localApprovalRoute(socket))
	timeout := 8 * time.Second
	if once {
		timeout = 32 * time.Second
	}
	socket.SetDeadline(time.Now().Add(timeout))
	if _, err = socket.Write([]byte{1}); err != nil {
		return nil, err
	}
	channel := tls.Client(socket, config)
	defer channel.Close()
	var challenge struct{ Nonce string }
	if err = readAccessMessage(channel, &challenge); err != nil {
		return nil, err
	}
	if !validPin(challenge.Nonce) {
		return nil, errors.New("Host has no active device challenge")
	}
	pub, err := signer.PublicKey()
	if err != nil {
		return nil, err
	}
	transcript := "piulink-device-access-v1\n" + pin + "\n" + challenge.Nonce + "\n" + fingerprint(config.Certificates[0].Certificate[0])
	sig, err := signer.Sign([]byte(transcript))
	if err != nil {
		return nil, err
	}
	proof := map[string]any{"key": pub, "signature": sig, "name": name, "invitation": invite, "requestApproval": once, "directAddress": len(invite) == 0}
	if password != "" {
		proof["password"] = password
	}
	data, err := json.Marshal(proof)
	if err != nil {
		return nil, err
	}
	defer clear(data)
	if len(data) > 4096 {
		return nil, errors.New("device proof is too large")
	}
	if err = binary.Write(channel, binary.BigEndian, uint32(len(data))); err != nil {
		return nil, err
	}
	if _, err = channel.Write(data); err != nil {
		return nil, err
	}
	waitStart := time.Now()
	if err = socket.SetReadDeadline(waitStart.Add(timeout)); err != nil {
		return nil, err
	}
	var reply struct{ Status, Method, LaunchPermit string }
	if err = readAccessMessage(channel, &reply); err != nil {
		var netErr net.Error
		timedOut := errors.As(err, &netErr) && netErr.Timeout()
		if once && (timedOut || errors.Is(err, io.EOF) || errors.Is(err, io.ErrUnexpectedEOF)) {
			status := "ApprovalInterrupted"
			if timedOut || time.Since(waitStart) >= 27*time.Second {
				status = "ApprovalTimedOut"
			}
			return &AccessGrant{Status: status}, nil
		}
		return nil, err
	}
	grant := &AccessGrant{Status: reply.Status, Method: reply.Method}
	if reply.Status == "Authorized" {
		if !validPin(reply.LaunchPermit) {
			return nil, errors.New("invalid Host permit")
		}
		grant.Permit = reply.LaunchPermit
		grant.Certificate = channel.ConnectionState().PeerCertificates[0].Raw
	} else if reply.LaunchPermit != "" {
		return nil, errors.New("unexpected Host permit")
	}
	return grant, nil
}

func PrepareDesktop(host, pin string, certPEM, keyPEM []byte, permit, id string) error {
	config, err := pinnedTLS(pin, certPEM, keyPEM)
	if err != nil {
		return err
	}
	if !validPin(permit) || len(id) != 36 {
		return errors.New("invalid desktop preparation")
	}
	transport := &http.Transport{TLSClientConfig: config}
	defer transport.CloseIdleConnections()
	client := http.Client{Transport: transport, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	data, err := json.Marshal(map[string]any{"exclusive": false, "requestId": id, "accessPermit": permit})
	if err != nil {
		return err
	}
	defer clear(data)
	request, err := http.NewRequestWithContext(ctx, "POST", "https://"+net.JoinHostPort(host, "48011")+"/v1/displays/select", bytes.NewReader(data))
	if err != nil {
		return err
	}
	request.Header.Set("Content-Type", "application/json")
	resp, err := client.Do(request)
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	if resp.StatusCode != 200 {
		return fmt.Errorf("Host could not prepare the desktop (%d)", resp.StatusCode)
	}
	body, err := io.ReadAll(io.LimitReader(resp.Body, 4097))
	if err != nil {
		return err
	}
	var reply struct{ Status, RequestId string }
	if len(body) > 4096 || json.Unmarshal(body, &reply) != nil || reply.Status != "ready" || !strings.EqualFold(reply.RequestId, id) {
		return errors.New("Host did not confirm this desktop request")
	}
	return nil
}
