package main

import (
	"bytes"
	"encoding/base64"
	"encoding/json"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"
)

type auditCapture struct {
	mu      sync.Mutex
	lines   []string
	records []punchAuditRecord
}

func (c *auditCapture) logger(fullIP bool, path string, maxBytes int64) *punchAuditLogger {
	return &punchAuditLogger{
		path:     path,
		fullIP:   fullIP,
		maxBytes: maxBytes,
		emitStdLog: func(line string) {
			c.mu.Lock()
			defer c.mu.Unlock()
			c.lines = append(c.lines, line)
			var rec punchAuditRecord
			if err := json.Unmarshal([]byte(line), &rec); err == nil {
				c.records = append(c.records, rec)
			}
		},
	}
}

func (c *auditCapture) count() int {
	c.mu.Lock()
	defer c.mu.Unlock()
	return len(c.records)
}

func (c *auditCapture) snapshot() ([]punchAuditRecord, []string) {
	c.mu.Lock()
	defer c.mu.Unlock()
	recs := append([]punchAuditRecord(nil), c.records...)
	lines := append([]string(nil), c.lines...)
	return recs, lines
}

func makeEnvelopePayload(t *testing.T, typ string, seq int, proof string, body any) json.RawMessage {
	t.Helper()
	bodyBytes, err := json.Marshal(body)
	if err != nil {
		t.Fatalf("marshal body: %v", err)
	}
	env := map[string]any{
		"v":     3,
		"type":  typ,
		"seq":   seq,
		"body":  string(bodyBytes),
		"proof": proof,
	}
	raw, err := json.Marshal(env)
	if err != nil {
		t.Fatalf("marshal envelope: %v", err)
	}
	return raw
}

func setupPunchTestEnv(t *testing.T, nowPtr *time.Time, logger *punchAuditLogger) (*punchState, *directory, string, string, string, string) {
	t.Helper()
	owner := strings.Repeat("a", 64)
	hostID := "00000000-0000-4000-8000-000000000042"
	room := roomKey(owner, hostID)
	server := httptest.NewTLSServer(nil)
	t.Cleanup(server.Close)
	cert := base64.StdEncoding.EncodeToString(server.Certificate().Raw)

	d := &directory{
		rooms: map[string]entry{room: {until: nowPtr.Add(10 * time.Minute)}},
		now:   func() time.Time { return *nowPtr },
	}
	s := &punchState{
		calls:    map[string]*call{},
		hosts:    map[string]hostPoll{room: {cert: cert, until: nowPtr.Add(10 * time.Minute), publicDirect: "enabled"}},
		hostWake: map[string]chan struct{}{},
		logger:   logger,
	}
	return s, d, owner, hostID, room, cert
}

func openTestCall(t *testing.T, s *punchState, d *directory, room, cert, callID, clientIP string, now time.Time) string {
	t.Helper()
	body, _ := json.Marshal(offer{
		ID:        callID,
		Time:      now.Unix(),
		Cert:      cert,
		Wrapped:   "SENSITIVE_WRAPPED_SECRET_VALUE",
		Signature: "SENSITIVE_SIGNATURE_SECRET_VALUE",
	})
	req := httptest.NewRequest("POST", prefix+"v2/open", bytes.NewReader(body))
	if clientIP != "" {
		req.Header.Set("X-PiuLink-Peer", clientIP)
	}
	w := httptest.NewRecorder()
	s.serve(w, req, room, d)
	if w.Code != 200 {
		t.Fatalf("v2/open got %d, want 200", w.Code)
	}
	var resp struct {
		Ticket string `json:"ticket"`
	}
	if err := json.Unmarshal(w.Body.Bytes(), &resp); err != nil || resp.Ticket == "" {
		t.Fatalf("invalid v2/open reply: %s", w.Body.String())
	}
	return resp.Ticket
}

func pollHostTicket(t *testing.T, s *punchState, d *directory, owner, hostID, cert, hostIP string) string {
	t.Helper()
	body, _ := json.Marshal(map[string]string{"hostId": hostID, "cert": cert})
	req := httptest.NewRequest("POST", prefix+"v2/host", bytes.NewReader(body))
	if hostIP != "" {
		req.Header.Set("X-PiuLink-Peer", hostIP)
	}
	w := httptest.NewRecorder()
	s.serve(w, req, owner, d)
	if w.Code != 200 {
		t.Fatalf("v2/host got %d, want 200", w.Code)
	}
	var resp struct {
		Ticket string `json:"ticket"`
	}
	if err := json.Unmarshal(w.Body.Bytes(), &resp); err != nil || resp.Ticket == "" {
		t.Fatalf("invalid v2/host reply: %s", w.Body.String())
	}
	return resp.Ticket
}

func sendV3Signal(t *testing.T, s *punchState, d *directory, ticket, callID, peerIP string, payload json.RawMessage) {
	t.Helper()
	body, _ := json.Marshal(map[string]any{"id": callID, "payload": payload})
	req := httptest.NewRequest("POST", prefix+"v3/signal", bytes.NewReader(body))
	if peerIP != "" {
		req.Header.Set("X-PiuLink-Peer", peerIP)
	}
	w := httptest.NewRecorder()
	s.serveV3(w, req, ticket, d)
	if w.Code != 200 {
		t.Fatalf("v3/signal got %d, want 200", w.Code)
	}
}

func TestPunchAuditV3SuccessBothReports(t *testing.T) {
	now := time.Date(2026, 12, 16, 2, 0, 0, 0, time.UTC)
	cap := &auditCapture{}
	s, d, owner, hostID, room, cert := setupPunchTestEnv(t, &now, cap.logger(false, "", 0))

	callID := strings.Repeat("1", 32)
	clientTicket := openTestCall(t, s, d, room, cert, callID, "203.0.113.10", now)
	hostTicket := pollHostTicket(t, s, d, owner, hostID, cert, "203.0.113.99")

	clientHello := makeEnvelopePayload(t, "hello", 1, "PROOF_CLIENT_1", map[string]any{
		"fingerprint": "FP_CLIENT_SECRET_12345",
		"nat": map[string]any{
			"v4Kind":      "sym_easy_inc",
			"v4Delta":     2,
			"v4PortHint":  "iana49k",
			"v6Reachable": true,
			"upnpMapped":  false,
		},
		"signalRttMs": 38,
		"candidates": []map[string]any{
			{"id": 1, "kind": "lan_v4", "addr": "10.12.34.56:50000", "pri": 100},
			{"id": 2, "kind": "srflx_v4", "addr": "100.64.1.20:51000", "pri": 80},
			{"id": 3, "kind": "host_v6", "addr": "[2001:db8:abcd::1]:50000", "pri": 90},
		},
	})
	hostHello := makeEnvelopePayload(t, "hello", 1, "PROOF_HOST_1", map[string]any{
		"fingerprint": "FP_HOST_SECRET_67890",
		"nat": map[string]any{
			"v4Kind":      "cone",
			"v4Delta":     0,
			"v4PortHint":  "high32k",
			"v6Reachable": false,
			"upnpMapped":  true,
		},
		"signalRttMs": 22,
		"candidates": []map[string]any{
			{"id": 1, "kind": "lan_v4", "addr": "192.168.1.10:40000", "pri": 100},
			{"id": 2, "kind": "upnp_v4", "addr": "172.16.8.9:40001", "pri": 95},
			{"id": 3, "kind": "srflx_v6", "addr": "[2001:db8:9999::2]:40002", "pri": 70},
		},
	})
	sendV3Signal(t, s, d, clientTicket, callID, "203.0.113.10", clientHello)
	sendV3Signal(t, s, d, hostTicket, callID, "203.0.113.99", hostHello)

	sendV3Signal(t, s, d, clientTicket, callID, "203.0.113.10", makeEnvelopePayload(t, "stage_sync", 2, "PROOF_SYNC_1", map[string]any{
		"stage": 1, "mode": "predict_delta",
	}))
	sendV3Signal(t, s, d, hostTicket, callID, "203.0.113.99", makeEnvelopePayload(t, "stage_sync", 2, "PROOF_SYNC_2", map[string]any{
		"stage": 2, "mode": "birthday_spray",
	}))
	sendV3Signal(t, s, d, clientTicket, callID, "203.0.113.10", makeEnvelopePayload(t, "punch_win", 3, "PROOF_WIN", map[string]any{
		"candAddr": "203.0.113.99:40001",
	}))

	now = now.Add(900 * time.Millisecond)
	sendV3Signal(t, s, d, clientTicket, callID, "203.0.113.10", makeEnvelopePayload(t, "punch_report", 4, "PROOF_REP_C", map[string]any{
		"outcome":     "success",
		"stage":       2,
		"durationMs":  850,
		"winPath":     "srflx_v4",
		"localNat":    "sym_easy_inc",
		"remoteNat":   "cone",
		"localDelta":  2,
		"remoteDelta": 0,
		"localV6":     true,
		"remoteV6":    false,
		"localUpnp":   false,
		"remoteUpnp":  true,
	}))
	if cap.count() != 0 {
		t.Fatalf("expected wait for second report before flushing, got %d records", cap.count())
	}

	now = now.Add(100 * time.Millisecond)
	sendV3Signal(t, s, d, hostTicket, callID, "203.0.113.99", makeEnvelopePayload(t, "punch_report", 3, "PROOF_REP_H", map[string]any{
		"outcome":    "success",
		"stage":      2,
		"durationMs": 860,
		"winPath":    "srflx_v4",
	}))

	if cap.count() != 1 {
		t.Fatalf("expected immediate flush after both reports, got %d", cap.count())
	}

	// Advancing past expiry must NOT flush a second time.
	now = now.Add(2 * time.Minute)
	s.PruneExpired(now)
	if cap.count() != 1 {
		t.Fatalf("expected exactly 1 audit record after expiry prune, got %d", cap.count())
	}

	recs, _ := cap.snapshot()
	rec := recs[0]
	if rec.CallID != callID || rec.Protocol != "v3" || rec.Outcome != "success" || rec.FlushReason != "both_reports" {
		t.Fatalf("unexpected header fields: %+v", rec)
	}
	if rec.WinPath != "srflx_v4" || rec.DurationMs != 850 || !rec.HostOfferDelivered || !rec.PunchWinSeen {
		t.Fatalf("unexpected summary fields: %+v", rec)
	}
	if rec.SamePublicIP == nil || *rec.SamePublicIP != false {
		t.Fatalf("expected samePublicIp=false, got %v", rec.SamePublicIP)
	}
	if rec.SamePublicSlash24 == nil || *rec.SamePublicSlash24 != true {
		t.Fatalf("expected samePublicSlash24=true, got %v", rec.SamePublicSlash24)
	}
	if rec.Client.PeerIP != "203.0.113.0/24" || rec.Host.PeerIP != "203.0.113.0/24" {
		t.Fatalf("expected /24 masked IPs, got client=%q host=%q", rec.Client.PeerIP, rec.Host.PeerIP)
	}
	if rec.Client.Nat == nil || rec.Client.Nat.V4Kind != "sym_easy_inc" || rec.Client.Nat.V4Delta != 2 || !rec.Client.Nat.V6Reachable {
		t.Fatalf("unexpected client nat: %+v", rec.Client.Nat)
	}
	if rec.Host.Nat == nil || rec.Host.Nat.V4Kind != "cone" || !rec.Host.Nat.UpnpMapped {
		t.Fatalf("unexpected host nat: %+v", rec.Host.Nat)
	}
	if rec.Client.SignalRttMs == nil || *rec.Client.SignalRttMs != 38 {
		t.Fatalf("unexpected client rtt: %v", rec.Client.SignalRttMs)
	}
	if rec.Client.Candidates == nil || rec.Client.Candidates.LanV4 != 1 || rec.Client.Candidates.SrflxV4 != 1 || rec.Client.Candidates.HostV6 != 1 {
		t.Fatalf("unexpected client candidates: %+v", rec.Client.Candidates)
	}
	if rec.Host.Candidates == nil || rec.Host.Candidates.LanV4 != 1 || rec.Host.Candidates.UpnpV4 != 1 || rec.Host.Candidates.SrflxV6 != 1 {
		t.Fatalf("unexpected host candidates: %+v", rec.Host.Candidates)
	}
	if strings.Join(rec.Client.PrivateNets, ",") != "10.x,100.64.x" {
		t.Fatalf("unexpected client privateNets: %v", rec.Client.PrivateNets)
	}
	if strings.Join(rec.Host.PrivateNets, ",") != "172.16.x,192.168.x" {
		t.Fatalf("unexpected host privateNets: %v", rec.Host.PrivateNets)
	}
	if len(rec.Stages) != 2 || rec.Stages[0] != 1 || rec.Stages[1] != 2 {
		t.Fatalf("unexpected stages: %v", rec.Stages)
	}
	if strings.Join(rec.Modes, ",") != "predict_delta,birthday_spray" {
		t.Fatalf("unexpected modes: %v", rec.Modes)
	}
}

func TestPunchAuditV3FailureSingleReportGrace(t *testing.T) {
	now := time.Date(2026, 12, 16, 2, 10, 0, 0, time.UTC)
	cap := &auditCapture{}
	s, d, owner, hostID, room, cert := setupPunchTestEnv(t, &now, cap.logger(false, "", 0))

	callID := strings.Repeat("2", 32)
	clientTicket := openTestCall(t, s, d, room, cert, callID, "198.51.100.5", now)
	hostTicket := pollHostTicket(t, s, d, owner, hostID, cert, "203.0.113.7")

	sendV3Signal(t, s, d, clientTicket, callID, "198.51.100.5", makeEnvelopePayload(t, "stage_sync", 1, "P1", map[string]any{
		"stage": 3, "mode": "dual_predict",
	}))
	sendV3Signal(t, s, d, hostTicket, callID, "203.0.113.7", makeEnvelopePayload(t, "hello", 1, "P2", map[string]any{
		"nat": map[string]any{"v4Kind": "sym_hard", "v4Delta": 0, "v4PortHint": "full"},
	}))
	now = now.Add(4 * time.Second)
	sendV3Signal(t, s, d, clientTicket, callID, "198.51.100.5", makeEnvelopePayload(t, "punch_report", 2, "P3", map[string]any{
		"outcome":    "failed",
		"stage":      3,
		"durationMs": 4100,
		"failReason": "sym_hard_timeout",
		"failDetail": "campus dual sym_hard no packet received",
	}))
	if cap.count() != 0 {
		t.Fatalf("should wait grace period after single report, got %d", cap.count())
	}

	now = now.Add(punchReportGrace)
	s.PruneExpired(now)
	if cap.count() != 1 {
		t.Fatalf("expected 1 record after grace flush, got %d", cap.count())
	}
	// Later full expiry should not duplicate.
	now = now.Add(2 * time.Minute)
	s.PruneExpired(now)
	if cap.count() != 1 {
		t.Fatalf("expected no duplicate on expiry, got %d", cap.count())
	}

	recs, _ := cap.snapshot()
	rec := recs[0]
	if rec.Outcome != "failed" || rec.FailReason != "sym_hard_timeout" || rec.FlushReason != "report_grace" {
		t.Fatalf("unexpected failure record: %+v", rec)
	}
	if rec.SamePublicSlash24 == nil || *rec.SamePublicSlash24 != false {
		t.Fatalf("expected samePublicSlash24=false, got %v", rec.SamePublicSlash24)
	}
}

func TestPunchAuditHostNeverJoinedAndV3NoReport(t *testing.T) {
	now := time.Date(2026, 12, 16, 2, 20, 0, 0, time.UTC)
	cap := &auditCapture{}
	s, d, owner, hostID, room, cert := setupPunchTestEnv(t, &now, cap.logger(false, "", 0))

	// Case 1: both join v3, neither sends punch_report
	id2 := strings.Repeat("4", 32)
	client2 := openTestCall(t, s, d, room, cert, id2, "198.51.100.13", now)
	host2 := pollHostTicket(t, s, d, owner, hostID, cert, "198.51.100.99")
	sendV3Signal(t, s, d, client2, id2, "198.51.100.13", makeEnvelopePayload(t, "hello", 1, "P2", map[string]any{}))
	sendV3Signal(t, s, d, host2, id2, "198.51.100.99", makeEnvelopePayload(t, "hello", 1, "P3", map[string]any{}))

	// Case 2: host never joins
	id1 := strings.Repeat("3", 32)
	client1 := openTestCall(t, s, d, room, cert, id1, "198.51.100.12", now)
	sendV3Signal(t, s, d, client1, id1, "198.51.100.12", makeEnvelopePayload(t, "hello", 1, "P1", map[string]any{
		"nat": map[string]any{"v4Kind": "cone"},
	}))

	now = now.Add(70 * time.Second)
	s.PruneExpired(now)
	recs, _ := cap.snapshot()
	if len(recs) != 2 {
		t.Fatalf("expected 2 expired records, got %d", len(recs))
	}
	byID := map[string]punchAuditRecord{}
	for _, r := range recs {
		byID[r.CallID] = r
	}
	if byID[id1].Outcome != "host_never_joined" || byID[id1].FlushReason != "expired" {
		t.Fatalf("unexpected id1 record: %+v", byID[id1])
	}
	if byID[id2].Outcome != "v3_expired_no_report" || byID[id2].FlushReason != "expired" {
		t.Fatalf("unexpected id2 record: %+v", byID[id2])
	}
}

func TestPunchAuditV2ExchangeFlow(t *testing.T) {
	now := time.Date(2026, 12, 16, 2, 30, 0, 0, time.UTC)
	cap := &auditCapture{}
	s, d, owner, hostID, room, cert := setupPunchTestEnv(t, &now, cap.logger(false, "", 0))

	callID := strings.Repeat("5", 32)
	clientTicket := openTestCall(t, s, d, room, cert, callID, "203.0.113.55", now)
	hostTicket := pollHostTicket(t, s, d, owner, hostID, cert, "203.0.113.55")

	sendV2 := func(ticket string, info iceInfo, want int) {
		t.Helper()
		b, _ := json.Marshal(map[string]any{"id": callID, "info": info})
		r := httptest.NewRequest("POST", prefix+"v2/exchange", bytes.NewReader(b))
		r.Header.Set("X-PiuLink-Peer", "203.0.113.55")
		w := httptest.NewRecorder()
		s.serve(w, r, ticket, d)
		if w.Code != want {
			t.Fatalf("v2/exchange got %d want %d", w.Code, want)
		}
	}

	source := iceInfo{
		User:     "SECRET_ICE_USER_01",
		Password: "SECRET_ICE_PASSWORD_0123456789",
		Proof:    strings.Repeat("p", 43),
		Candidates: []string{
			"123456 1 udp 2130706431 10.20.30.40 55000 typ host ufrag abcde generation 0",
		},
	}
	host := iceInfo{
		User:        "SECRET_ICE_USER_02",
		Password:    "SECRET_ICE_PASSWORD_9876543210",
		Proof:       strings.Repeat("q", 43),
		Fingerprint: strings.Repeat("f", 64),
		Candidates: []string{
			"456 1 udp 100 203.0.113.55 50000 typ srflx raddr 100.64.5.6 rport 50000 ufrag abcde generation 0",
		},
	}
	sendV2(clientTicket, source, 204)
	sendV2(hostTicket, host, 200)

	now = now.Add(70 * time.Second)
	s.PruneExpired(now)

	recs, lines := cap.snapshot()
	if len(recs) != 1 {
		t.Fatalf("expected 1 v2 record, got %d", len(recs))
	}
	rec := recs[0]
	if rec.Protocol != "v2" || rec.Outcome != "v2_completed_or_expired" {
		t.Fatalf("unexpected v2 record: %+v", rec)
	}
	if rec.SamePublicIP == nil || !*rec.SamePublicIP || rec.SamePublicSlash24 == nil || !*rec.SamePublicSlash24 {
		t.Fatalf("expected samePublicIp & samePublicSlash24 true, got %v %v", rec.SamePublicIP, rec.SamePublicSlash24)
	}
	if rec.Client.Candidates == nil || rec.Client.Candidates.V2HostV4 != 1 {
		t.Fatalf("unexpected v2 client candidates: %+v", rec.Client.Candidates)
	}
	if rec.Host.Candidates == nil || rec.Host.Candidates.V2SrflxV4 != 1 {
		t.Fatalf("unexpected v2 host candidates: %+v", rec.Host.Candidates)
	}
	if strings.Join(rec.Host.PrivateNets, ",") != "100.64.x" {
		t.Fatalf("expected raddr 100.64.x detected, got %v", rec.Host.PrivateNets)
	}
	for _, secret := range []string{clientTicket, hostTicket, source.User, source.Password, source.Proof, host.Fingerprint, cert, room, owner} {
		if strings.Contains(lines[0], secret) {
			t.Fatalf("sensitive material leaked into v2 audit line: %q", secret)
		}
	}
}

func TestPunchAuditNoSensitiveFieldsAndIPMasking(t *testing.T) {
	now := time.Date(2026, 12, 16, 2, 40, 0, 0, time.UTC)

	// Masked mode with IPv6
	capMasked := &auditCapture{}
	s1, d1, owner, hostID, room, cert := setupPunchTestEnv(t, &now, capMasked.logger(false, "", 0))
	callID := strings.Repeat("6", 32)
	cTicket := openTestCall(t, s1, d1, room, cert, callID, "2001:db8:abcd:1234::56", now)
	hTicket := pollHostTicket(t, s1, d1, owner, hostID, cert, "2001:db8:abcd:9999::77")

	secretProof := "SUPER_SECRET_PROOF_TOKEN_XYZ"
	secretFP := "SUPER_SECRET_FINGERPRINT_ABC"
	sendV3Signal(t, s1, d1, cTicket, callID, "2001:db8:abcd:1234::56", makeEnvelopePayload(t, "hello", 1, secretProof, map[string]any{
		"fingerprint": secretFP,
		"nat":         map[string]any{"v4Kind": "open", "v6Reachable": true},
	}))
	sendV3Signal(t, s1, d1, cTicket, callID, "2001:db8:abcd:1234::56", makeEnvelopePayload(t, "punch_report", 2, secretProof, map[string]any{"outcome": "success"}))
	sendV3Signal(t, s1, d1, hTicket, callID, "2001:db8:abcd:9999::77", makeEnvelopePayload(t, "punch_report", 1, secretProof, map[string]any{"outcome": "success"}))

	recs, lines := capMasked.snapshot()
	if len(recs) != 1 {
		t.Fatalf("expected 1 record, got %d", len(recs))
	}
	if recs[0].Client.PeerIP != "2001:db8:abcd::/48" || recs[0].Host.PeerIP != "2001:db8:abcd::/48" {
		t.Fatalf("expected /48 IPv6 mask, got client=%q host=%q", recs[0].Client.PeerIP, recs[0].Host.PeerIP)
	}
	if recs[0].SamePublicSlash24 != nil {
		t.Fatalf("expected nil samePublicSlash24 for IPv6, got %v", *recs[0].SamePublicSlash24)
	}
	for _, secret := range []string{
		cTicket, hTicket, owner, room, cert, secretProof, secretFP,
		"SENSITIVE_WRAPPED_SECRET_VALUE", "SENSITIVE_SIGNATURE_SECRET_VALUE",
		"2001:db8:abcd:1234::56", "2001:db8:abcd:9999::77",
	} {
		if strings.Contains(lines[0], secret) {
			t.Fatalf("sensitive value leaked in masked audit JSON: %q", secret)
		}
	}

	// Full IP mode
	capFull := &auditCapture{}
	s2, d2, owner2, hostID2, room2, cert2 := setupPunchTestEnv(t, &now, capFull.logger(true, "", 0))
	callID2 := strings.Repeat("7", 32)
	cTicket2 := openTestCall(t, s2, d2, room2, cert2, callID2, "203.0.113.42", now)
	hTicket2 := pollHostTicket(t, s2, d2, owner2, hostID2, cert2, "198.51.100.88")
	sendV3Signal(t, s2, d2, cTicket2, callID2, "203.0.113.42", makeEnvelopePayload(t, "punch_report", 1, "P", map[string]any{"outcome": "success"}))
	sendV3Signal(t, s2, d2, hTicket2, callID2, "198.51.100.88", makeEnvelopePayload(t, "punch_report", 1, "P", map[string]any{"outcome": "success"}))
	recsFull, _ := capFull.snapshot()
	if len(recsFull) != 1 || recsFull[0].Client.PeerIP != "203.0.113.42" || recsFull[0].Host.PeerIP != "198.51.100.88" {
		t.Fatalf("expected full IPs when fullIP=true, got %+v", recsFull)
	}
}

func TestPunchAuditJSONLFileWriteAndRotation(t *testing.T) {
	tmp := t.TempDir()
	logPath := filepath.Join(tmp, "nested", "audit", "punch.jsonl")
	cap := &auditCapture{}
	logger := cap.logger(false, logPath, 450)

	for i := 0; i < 6; i++ {
		logger.emit(punchAuditRecord{
			Timestamp:   time.Date(2026, 12, 16, 3, 0, i, 0, time.UTC).Format(time.RFC3339Nano),
			CallID:      strings.Repeat(string(rune('a'+i)), 32),
			Protocol:    "v3",
			Outcome:     "success",
			FlushReason: "both_reports",
			DurationMs:  int64(100 + i),
		})
	}

	mainBytes, err := os.ReadFile(logPath)
	if err != nil {
		t.Fatalf("read main jsonl: %v", err)
	}
	backupBytes, err := os.ReadFile(logPath + ".1")
	if err != nil {
		t.Fatalf("read rotated jsonl.1: %v", err)
	}
	parseLines := func(raw []byte) []punchAuditRecord {
		var out []punchAuditRecord
		for _, line := range strings.Split(strings.TrimSpace(string(raw)), "\n") {
			if line == "" {
				continue
			}
			var rec punchAuditRecord
			if err := json.Unmarshal([]byte(line), &rec); err != nil {
				t.Fatalf("invalid jsonl line %q: %v", line, err)
			}
			out = append(out, rec)
		}
		return out
	}
	mainRecs := parseLines(mainBytes)
	backupRecs := parseLines(backupBytes)
	if len(mainRecs) == 0 || len(backupRecs) == 0 {
		t.Fatalf("expected non-empty main (%d) and backup (%d) after rotation", len(mainRecs), len(backupRecs))
	}
	if int64(len(mainBytes)) > 450 {
		t.Fatalf("main jsonl size %d exceeded rotation threshold 450", len(mainBytes))
	}
}
