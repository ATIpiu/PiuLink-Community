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
	"unicode/utf8"
)

type auditCapture struct {
	mu      sync.Mutex
	lines   []string
	records []punchAuditRecord
}

func (c *auditCapture) logger(fullIP bool, path string, maxBytes int64, nowFn func() time.Time) *punchAuditLogger {
	return &punchAuditLogger{
		path:          path,
		fullIP:        fullIP,
		maxBytes:      maxBytes,
		retentionDays: defaultPunchLogRetentionDays,
		now:           nowFn,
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
	req.RemoteAddr = "127.0.0.1:12345"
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
	req.RemoteAddr = "127.0.0.1:12345"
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
	req.RemoteAddr = "127.0.0.1:12345"
	if peerIP != "" {
		req.Header.Set("X-PiuLink-Peer", peerIP)
	}
	w := httptest.NewRecorder()
	s.serveV3(w, req, ticket, d)
	if w.Code != 200 {
		t.Fatalf("v3/signal got %d, want 200", w.Code)
	}
}

func TestPunchAuditV3SuccessSkipped(t *testing.T) {
	now := time.Date(2026, 12, 16, 2, 0, 0, 0, time.UTC)
	cap := &auditCapture{}
	s, d, owner, hostID, room, cert := setupPunchTestEnv(t, &now, cap.logger(false, "", 0, func() time.Time { return now }))

	callID := strings.Repeat("1", 32)
	clientTicket := openTestCall(t, s, d, room, cert, callID, "203.0.113.10", now)
	hostTicket := pollHostTicket(t, s, d, owner, hostID, cert, "203.0.113.99")

	sendV3Signal(t, s, d, clientTicket, callID, "203.0.113.10", makeEnvelopePayload(t, "hello", 1, "P1", map[string]any{
		"nat": map[string]any{"v4Kind": "cone"},
	}))
	sendV3Signal(t, s, d, hostTicket, callID, "203.0.113.99", makeEnvelopePayload(t, "hello", 1, "P2", map[string]any{
		"nat": map[string]any{"v4Kind": "cone"},
	}))
	sendV3Signal(t, s, d, clientTicket, callID, "203.0.113.10", makeEnvelopePayload(t, "punch_report", 2, "P3", map[string]any{
		"outcome": "connected", "stage": 0, "durationMs": 120, "winPath": "srflx_v4",
	}))
	sendV3Signal(t, s, d, hostTicket, callID, "203.0.113.99", makeEnvelopePayload(t, "punch_report", 2, "P4", map[string]any{
		"outcome": "connected", "stage": 0, "durationMs": 130, "winPath": "srflx_v4",
	}))

	now = now.Add(2 * time.Minute)
	s.PruneExpired(now)
	if cap.count() != 0 {
		t.Fatalf("expected successful punch to be skipped, got %d records", cap.count())
	}
}

func TestPunchAuditV3FailureCompactKeyFields(t *testing.T) {
	now := time.Date(2026, 12, 16, 2, 10, 0, 0, time.UTC)
	cap := &auditCapture{}
	s, d, owner, hostID, room, cert := setupPunchTestEnv(t, &now, cap.logger(false, "", 0, func() time.Time { return now }))

	callID := strings.Repeat("2", 32)
	clientTicket := openTestCall(t, s, d, room, cert, callID, "203.0.113.10", now)
	hostTicket := pollHostTicket(t, s, d, owner, hostID, cert, "203.0.113.99")

	sendV3Signal(t, s, d, clientTicket, callID, "203.0.113.10", makeEnvelopePayload(t, "hello", 1, "P1", map[string]any{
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
	}))
	sendV3Signal(t, s, d, hostTicket, callID, "203.0.113.99", makeEnvelopePayload(t, "hello", 1, "P2", map[string]any{
		"nat": map[string]any{"v4Kind": "sym_hard", "v4Delta": 0, "v4PortHint": "full"},
	}))
	sendV3Signal(t, s, d, clientTicket, callID, "203.0.113.10", makeEnvelopePayload(t, "stage_sync", 2, "P3", map[string]any{
		"stage": 2, "mode": "birthday_spray",
	}))

	now = now.Add(4 * time.Second)
	sendV3Signal(t, s, d, clientTicket, callID, "203.0.113.10", makeEnvelopePayload(t, "punch_report", 3, "P4", map[string]any{
		"outcome":    "failed",
		"stage":      2,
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
		t.Fatalf("expected 1 failure record after grace flush, got %d", cap.count())
	}
	now = now.Add(2 * time.Minute)
	s.PruneExpired(now)
	if cap.count() != 1 {
		t.Fatalf("expected no duplicate on expiry, got %d", cap.count())
	}

	recs, lines := cap.snapshot()
	rec := recs[0]
	if rec.CallID != callID[:12] || rec.Protocol != "v3" || rec.Outcome != "failed" || rec.Reason != "sym_hard_timeout" {
		t.Fatalf("unexpected failure header: %+v", rec)
	}
	if rec.DurationMs != 4100 || rec.Stage == nil || *rec.Stage != 2 || strings.Join(rec.Modes, ",") != "birthday_spray" {
		t.Fatalf("unexpected failure summary: %+v", rec)
	}
	if rec.SamePublicIP == nil || *rec.SamePublicIP || rec.SamePublicSlash24 == nil || !*rec.SamePublicSlash24 {
		t.Fatalf("unexpected sameIp/same24: %v %v", rec.SamePublicIP, rec.SamePublicSlash24)
	}
	if rec.Client.PeerIP != "203.0.113.0/24" || rec.Client.NatKind != "sym_easy_inc" || rec.Client.Delta != 2 || rec.Client.PortPool != "iana49k" {
		t.Fatalf("unexpected client summary: %+v", rec.Client)
	}
	if rec.Client.Candidates == nil || rec.Client.Candidates.LanV4 != 1 || rec.Client.Candidates.SrflxV4 != 1 || rec.Client.Candidates.V6 != 1 {
		t.Fatalf("unexpected client candidates: %+v", rec.Client.Candidates)
	}
	if strings.Join(rec.Client.PrivateNets, ",") != "10.x,100.64.x" {
		t.Fatalf("unexpected client priv: %v", rec.Client.PrivateNets)
	}
	if rec.Host.NatKind != "sym_hard" || rec.Host.NotJoined {
		t.Fatalf("unexpected host summary: %+v", rec.Host)
	}
	for _, secret := range []string{clientTicket, hostTicket, owner, room, cert, "FP_CLIENT_SECRET_12345", "SENSITIVE_WRAPPED_SECRET_VALUE"} {
		if strings.Contains(lines[0], secret) {
			t.Fatalf("sensitive value leaked: %q", secret)
		}
	}
}

func TestPunchAuditHostNeverJoinedAndV3NoReport(t *testing.T) {
	now := time.Date(2026, 12, 16, 2, 20, 0, 0, time.UTC)
	cap := &auditCapture{}
	s, d, owner, hostID, room, cert := setupPunchTestEnv(t, &now, cap.logger(false, "", 0, func() time.Time { return now }))

	id2 := strings.Repeat("4", 32)
	client2 := openTestCall(t, s, d, room, cert, id2, "198.51.100.13", now)
	host2 := pollHostTicket(t, s, d, owner, hostID, cert, "198.51.100.99")
	sendV3Signal(t, s, d, client2, id2, "198.51.100.13", makeEnvelopePayload(t, "hello", 1, "P2", map[string]any{}))
	sendV3Signal(t, s, d, host2, id2, "198.51.100.99", makeEnvelopePayload(t, "hello", 1, "P3", map[string]any{}))

	id1 := strings.Repeat("3", 32)
	client1 := openTestCall(t, s, d, room, cert, id1, "198.51.100.12", now)
	sendV3Signal(t, s, d, client1, id1, "198.51.100.12", makeEnvelopePayload(t, "hello", 1, "P1", map[string]any{
		"nat": map[string]any{"v4Kind": "cone"},
	}))

	now = now.Add(70 * time.Second)
	s.PruneExpired(now)
	recs, _ := cap.snapshot()
	if len(recs) != 2 {
		t.Fatalf("expected 2 failure/expired records, got %d", len(recs))
	}
	byID := map[string]punchAuditRecord{}
	for _, r := range recs {
		byID[r.CallID] = r
	}
	if byID[id1[:12]].Outcome != "host_never_joined" || !byID[id1[:12]].Host.NotJoined {
		t.Fatalf("unexpected id1 record: %+v", byID[id1[:12]])
	}
	if byID[id2[:12]].Outcome != "v3_expired_no_report" {
		t.Fatalf("unexpected id2 record: %+v", byID[id2[:12]])
	}
}

func TestPunchAuditV2CompletedSkipped(t *testing.T) {
	now := time.Date(2026, 12, 16, 2, 30, 0, 0, time.UTC)
	cap := &auditCapture{}
	s, d, owner, hostID, room, cert := setupPunchTestEnv(t, &now, cap.logger(false, "", 0, func() time.Time { return now }))

	callID := strings.Repeat("5", 32)
	clientTicket := openTestCall(t, s, d, room, cert, callID, "203.0.113.55", now)
	hostTicket := pollHostTicket(t, s, d, owner, hostID, cert, "203.0.113.55")

	sendV2 := func(ticket string, info iceInfo, want int) {
		t.Helper()
		b, _ := json.Marshal(map[string]any{"id": callID, "info": info})
		r := httptest.NewRequest("POST", prefix+"v2/exchange", bytes.NewReader(b))
		r.RemoteAddr = "127.0.0.1:12345"
		r.Header.Set("X-PiuLink-Peer", "203.0.113.55")
		w := httptest.NewRecorder()
		s.serve(w, r, ticket, d)
		if w.Code != want {
			t.Fatalf("v2/exchange got %d want %d", w.Code, want)
		}
	}
	sendV2(clientTicket, iceInfo{
		User: "U1", Password: "P1", Proof: strings.Repeat("p", 43),
		Candidates: []string{"123 1 udp 100 10.20.30.40 55000 typ host ufrag abc generation 0"},
	}, 204)
	sendV2(hostTicket, iceInfo{
		User: "U2", Password: "P2", Proof: strings.Repeat("q", 43), Fingerprint: strings.Repeat("f", 64),
		Candidates: []string{"456 1 udp 100 203.0.113.55 50000 typ srflx raddr 100.64.5.6 rport 50000 ufrag abc generation 0"},
	}, 200)

	now = now.Add(70 * time.Second)
	s.PruneExpired(now)
	if cap.count() != 0 {
		t.Fatalf("expected legacy v2_completed_or_expired to be skipped, got %d", cap.count())
	}
}

func TestPunchAuditIPMaskingAndFullIP(t *testing.T) {
	now := time.Date(2026, 12, 16, 2, 40, 0, 0, time.UTC)

	capMasked := &auditCapture{}
	s1, d1, owner, hostID, room, cert := setupPunchTestEnv(t, &now, capMasked.logger(false, "", 0, func() time.Time { return now }))
	callID := strings.Repeat("6", 32)
	cTicket := openTestCall(t, s1, d1, room, cert, callID, "2001:db8:abcd:1234::56", now)
	hTicket := pollHostTicket(t, s1, d1, owner, hostID, cert, "2001:db8:abcd:9999::77")

	sendV3Signal(t, s1, d1, cTicket, callID, "2001:db8:abcd:1234::56", makeEnvelopePayload(t, "punch_report", 1, "P", map[string]any{"outcome": "failed", "failReason": "timeout"}))
	sendV3Signal(t, s1, d1, hTicket, callID, "2001:db8:abcd:9999::77", makeEnvelopePayload(t, "punch_report", 1, "P", map[string]any{"outcome": "failed", "failReason": "timeout"}))

	recs, lines := capMasked.snapshot()
	if len(recs) != 1 || recs[0].Client.PeerIP != "2001:db8:abcd::/48" || recs[0].Host.PeerIP != "2001:db8:abcd::/48" {
		t.Fatalf("expected /48 IPv6 mask, got %+v", recs)
	}
	if strings.Contains(lines[0], "2001:db8:abcd:1234::56") || strings.Contains(lines[0], "2001:db8:abcd:9999::77") {
		t.Fatalf("raw IPv6 leaked in masked mode: %s", lines[0])
	}

	capFull := &auditCapture{}
	s2, d2, owner2, hostID2, room2, cert2 := setupPunchTestEnv(t, &now, capFull.logger(true, "", 0, func() time.Time { return now }))
	callID2 := strings.Repeat("7", 32)
	cTicket2 := openTestCall(t, s2, d2, room2, cert2, callID2, "203.0.113.42", now)
	hTicket2 := pollHostTicket(t, s2, d2, owner2, hostID2, cert2, "198.51.100.88")
	sendV3Signal(t, s2, d2, cTicket2, callID2, "203.0.113.42", makeEnvelopePayload(t, "punch_report", 1, "P", map[string]any{"outcome": "failed"}))
	sendV3Signal(t, s2, d2, hTicket2, callID2, "198.51.100.88", makeEnvelopePayload(t, "punch_report", 1, "P", map[string]any{"outcome": "failed"}))
	recsFull, _ := capFull.snapshot()
	if len(recsFull) != 1 || recsFull[0].Client.PeerIP != "203.0.113.42" || recsFull[0].Host.PeerIP != "198.51.100.88" {
		t.Fatalf("expected full IPs when fullIP=true, got %+v", recsFull)
	}
}

func TestPunchAuditDailyFilesRotationAnd7DayRetention(t *testing.T) {
	tmp := t.TempDir()
	basePath := filepath.Join(tmp, "audit", "punch-audit.jsonl")
	curTime := time.Date(2026, 12, 16, 3, 0, 0, 0, time.UTC)

	// Pre-populate files from 8 days ago (must delete), 7 days ago (must delete), 6 days ago (must keep).
	dir := filepath.Dir(basePath)
	if err := os.MkdirAll(dir, 0o755); err != nil {
		t.Fatalf("mkdir: %v", err)
	}
	old8 := filepath.Join(dir, "punch-audit-2026-12-08.jsonl")
	old7 := filepath.Join(dir, "punch-audit-2026-12-09.jsonl")
	old7Rot := filepath.Join(dir, "punch-audit-2026-12-09.jsonl.1")
	keep6 := filepath.Join(dir, "punch-audit-2026-12-10.jsonl")
	unrelated := filepath.Join(dir, "keep-me.txt")
	for _, f := range []string{old8, old7, old7Rot, keep6, unrelated} {
		if err := os.WriteFile(f, []byte("{}\n"), 0o644); err != nil {
			t.Fatalf("seed %s: %v", f, err)
		}
	}

	cap := &auditCapture{}
	logger := cap.logger(false, basePath, 350, func() time.Time { return curTime })

	// Emitting a success or cancelled record must NOT write anything.
	logger.emit(punchAuditRecord{
		Timestamp: curTime.Format(time.RFC3339),
		CallID:    "aaaaaaaaaaaa",
		Protocol:  "v3",
		Outcome:   "connected",
	})
	logger.emit(punchAuditRecord{
		Timestamp: curTime.Format(time.RFC3339),
		CallID:    "bbbbbbbbbbbb",
		Protocol:  "v3",
		Outcome:   "cancelled",
	})
	todayFile := filepath.Join(dir, "punch-audit-2026-12-16.jsonl")
	if _, err := os.Stat(todayFile); !os.IsNotExist(err) {
		t.Fatalf("success record must not create log file")
	}

	// Emit multiple failure records to trigger daily write + 7-day prune + .1 size rotation.
	for i := 0; i < 6; i++ {
		logger.emit(punchAuditRecord{
			Timestamp:  curTime.Add(time.Duration(i) * time.Second).Format(time.RFC3339),
			CallID:     strings.Repeat(string(rune('a'+i)), 12),
			Protocol:   "v3",
			Outcome:    "failed",
			Reason:     "timeout",
			DurationMs: int64(1000 + i),
		})
	}

	if _, err := os.Stat(todayFile); err != nil {
		t.Fatalf("expected today file %s: %v", todayFile, err)
	}
	if _, err := os.Stat(todayFile + ".1"); err != nil {
		t.Fatalf("expected rotated today file %s.1: %v", todayFile, err)
	}
	for _, deleted := range []string{old8, old7, old7Rot} {
		if _, err := os.Stat(deleted); !os.IsNotExist(err) {
			t.Fatalf("expected expired file %s to be deleted", deleted)
		}
	}
	for _, kept := range []string{keep6, unrelated} {
		if _, err := os.Stat(kept); err != nil {
			t.Fatalf("expected recent/unrelated file %s to remain: %v", kept, err)
		}
	}
}

func TestPunchStatsSummaryAggregationAndFlush(t *testing.T) {
	dir := t.TempDir()
	auditBase := filepath.Join(dir, "punch-audit.jsonl")
	curTime := time.Date(2026, 12, 17, 10, 0, 0, 0, time.UTC)

	var statsLines []string
	logger := &punchAuditLogger{
		path:          auditBase,
		statsInterval: 5 * time.Minute,
		maxBytes:      defaultPunchLogMaxBytes,
		retentionDays: defaultPunchLogRetentionDays,
		now:           func() time.Time { return curTime },
		emitStdLog:    func(string) {},
		emitStatsLog: func(line string) {
			statsLines = append(statsLines, line)
		},
	}

	s0, s2 := 0, 2
	// 2 successes (dropped from audit, counted in stats), 1 failure, 1 cancelled, 1 host_never_joined.
	logger.emit(punchAuditRecord{
		Timestamp: curTime.Format(time.RFC3339),
		CallID:    "111111111111",
		Protocol:  "v3",
		Outcome:   "ok",
		WinPath:   "srflx_v4",
		Stage:     &s0,
		Client:    punchPeerSummary{PeerIP: "203.0.113.0/24", NatKind: "cone"},
		Host:      punchPeerSummary{PeerIP: "198.51.100.0/24", NatKind: "cone"},
	})
	logger.emit(punchAuditRecord{
		Timestamp: curTime.Add(10 * time.Second).Format(time.RFC3339),
		CallID:    "222222222222",
		Protocol:  "v3",
		Outcome:   "connected",
		WinPath:   "birthday",
		Stage:     &s2,
		Client:    punchPeerSummary{PeerIP: "203.0.113.0/24", NatKind: "sym_hard"},
		Host:      punchPeerSummary{PeerIP: "198.51.100.0/24", NatKind: "cone"},
	})
	logger.emit(punchAuditRecord{
		Timestamp: curTime.Add(20 * time.Second).Format(time.RFC3339),
		CallID:    "333333333333",
		Protocol:  "v3",
		Outcome:   "failed",
		Reason:    "timeout",
		Stage:     &s2,
		Client:    punchPeerSummary{PeerIP: "203.0.113.0/24", NatKind: "sym_hard"},
		Host:      punchPeerSummary{PeerIP: "198.51.100.0/24", NatKind: "cone"},
	})
	logger.emit(punchAuditRecord{
		Timestamp: curTime.Add(30 * time.Second).Format(time.RFC3339),
		CallID:    "444444444444",
		Protocol:  "v3",
		Outcome:   "cancelled",
		Client:    punchPeerSummary{NatKind: "cone"},
		Host:      punchPeerSummary{NatKind: "cone"},
	})
	logger.emit(punchAuditRecord{
		Timestamp: curTime.Add(40 * time.Second).Format(time.RFC3339),
		CallID:    "555555555555",
		Protocol:  "v3",
		Outcome:   "host_never_joined",
		Client:    punchPeerSummary{NatKind: "cone"},
		Host:      punchPeerSummary{NotJoined: true},
	})

	// Not yet past statsInterval -> no stats file yet.
	statsFile := filepath.Join(dir, "punch-stats-2026-12-17.jsonl")
	if _, err := os.Stat(statsFile); !os.IsNotExist(err) {
		t.Fatalf("expected stats file not flushed before interval")
	}

	// Advance past 5m interval and flush via maybeFlushStats.
	curTime = curTime.Add(6 * time.Minute)
	logger.maybeFlushStats(curTime)

	raw, err := os.ReadFile(statsFile)
	if err != nil {
		t.Fatalf("expected stats file %s: %v", statsFile, err)
	}
	if strings.Contains(string(raw), "203.0.113") || strings.Contains(string(raw), "198.51.100") {
		t.Fatalf("stats summary must not contain any peer IPs: %s", string(raw))
	}
	var sum punchStatsSummary
	if err := json.Unmarshal(bytes.TrimSpace(raw), &sum); err != nil {
		t.Fatalf("unmarshal stats summary: %v", err)
	}
	if sum.Total != 5 || sum.OK != 2 || sum.Failed != 1 || sum.Cancelled != 1 || sum.HostNeverJoined != 1 {
		t.Fatalf("unexpected totals: %+v", sum)
	}
	if sum.ByWinPath["srflx_v4"] != 1 || sum.ByWinPath["birthday"] != 1 {
		t.Fatalf("unexpected winPath breakdown: %+v", sum.ByWinPath)
	}
	if sum.ByStageOK["0"] != 1 || sum.ByStageOK["2"] != 1 || sum.ByStageFail["2"] != 1 {
		t.Fatalf("unexpected stage breakdown: ok=%+v fail=%+v", sum.ByStageOK, sum.ByStageFail)
	}
	if got := sum.ByNatPair["sym_hard->cone"]; got == nil || got.OK != 1 || got.Failed != 1 {
		t.Fatalf("unexpected sym_hard->cone counts: %+v", got)
	}
	if len(statsLines) != 1 {
		t.Fatalf("expected 1 stats callback line, got %d", len(statsLines))
	}
}

func TestPunchAuditConflictAndPeerOutcomeCombinations(t *testing.T) {
	now := time.Date(2026, 12, 17, 11, 0, 0, 0, time.UTC)
	cap := &auditCapture{}
	var statsLines []string
	logger := cap.logger(false, "", 0, func() time.Time { return now })
	logger.statsInterval = 5 * time.Minute
	logger.emitStatsLog = func(line string) {
		statsLines = append(statsLines, line)
	}
	s, d, owner, hostID, room, cert := setupPunchTestEnv(t, &now, logger)

	// 1. Client ok + Host fail -> conflict (not dropped, counted as failed, not ok)
	id1 := strings.Repeat("a", 32)
	c1 := openTestCall(t, s, d, room, cert, id1, "203.0.113.10", now)
	h1 := pollHostTicket(t, s, d, owner, hostID, cert, "198.51.100.10")
	sendV3Signal(t, s, d, c1, id1, "203.0.113.10", makeEnvelopePayload(t, "punch_report", 1, "P1", map[string]any{
		"outcome": "connected", "stage": 0, "durationMs": 150, "winPath": "srflx_v4", "localNat": "cone",
	}))
	sendV3Signal(t, s, d, h1, id1, "198.51.100.10", makeEnvelopePayload(t, "punch_report", 1, "P2", map[string]any{
		"outcome": "failed", "stage": 1, "durationMs": 4000, "failReason": "timeout", "failDetail": "host timed out", "localNat": "sym_hard",
	}))

	// 2. Host ok + Client fail -> conflict (reverse role order)
	id2 := strings.Repeat("b", 32)
	c2 := openTestCall(t, s, d, room, cert, id2, "203.0.113.11", now)
	h2 := pollHostTicket(t, s, d, owner, hostID, cert, "198.51.100.11")
	sendV3Signal(t, s, d, h2, id2, "198.51.100.11", makeEnvelopePayload(t, "punch_report", 1, "P1", map[string]any{
		"outcome": "connected", "stage": 2, "durationMs": 220, "winPath": "birthday", "localNat": "cone",
	}))
	sendV3Signal(t, s, d, c2, id2, "203.0.113.11", makeEnvelopePayload(t, "punch_report", 1, "P2", map[string]any{
		"outcome": "failed", "stage": 2, "durationMs": 5000, "failReason": "sym_hard_timeout", "failDetail": "client timed out", "localNat": "sym_hard",
	}))

	// 3. Both fail -> failed (not dropped)
	id3 := strings.Repeat("c", 32)
	c3 := openTestCall(t, s, d, room, cert, id3, "203.0.113.12", now)
	h3 := pollHostTicket(t, s, d, owner, hostID, cert, "198.51.100.12")
	sendV3Signal(t, s, d, c3, id3, "203.0.113.12", makeEnvelopePayload(t, "punch_report", 1, "P1", map[string]any{
		"outcome": "failed", "stage": 2, "failReason": "timeout", "localNat": "sym_hard",
	}))
	sendV3Signal(t, s, d, h3, id3, "198.51.100.12", makeEnvelopePayload(t, "punch_report", 1, "P2", map[string]any{
		"outcome": "failed", "stage": 2, "failReason": "timeout", "localNat": "sym_hard",
	}))

	// 4. Both cancel -> cancelled (dropped from audit, counted as cancelled)
	id4 := strings.Repeat("d", 32)
	c4 := openTestCall(t, s, d, room, cert, id4, "203.0.113.13", now)
	h4 := pollHostTicket(t, s, d, owner, hostID, cert, "198.51.100.13")
	sendV3Signal(t, s, d, c4, id4, "203.0.113.13", makeEnvelopePayload(t, "punch_report", 1, "P1", map[string]any{
		"outcome": "cancelled", "failReason": "cancelled",
	}))
	sendV3Signal(t, s, d, h4, id4, "198.51.100.13", makeEnvelopePayload(t, "punch_report", 1, "P2", map[string]any{
		"outcome": "cancelled", "failReason": "cancelled",
	}))

	// 5. Single-peer report (only host reports success) -> flushed after grace, dropped from audit, counted as OK
	id5 := strings.Repeat("e", 32)
	_ = openTestCall(t, s, d, room, cert, id5, "203.0.113.14", now)
	h5 := pollHostTicket(t, s, d, owner, hostID, cert, "198.51.100.14")
	sendV3Signal(t, s, d, h5, id5, "198.51.100.14", makeEnvelopePayload(t, "punch_report", 1, "P1", map[string]any{
		"outcome": "connected", "stage": 0, "winPath": "lan_v4", "localNat": "cone",
	}))

	now = now.Add(punchReportGrace + time.Second)
	s.PruneExpired(now)

	recs, _ := cap.snapshot()
	if len(recs) != 3 {
		t.Fatalf("expected 3 emitted audit records (2 conflicts + 1 both-failed), got %d: %+v", len(recs), recs)
	}
	byID := map[string]punchAuditRecord{}
	for _, r := range recs {
		byID[r.CallID] = r
	}

	r1 := byID[id1[:12]]
	if r1.Outcome != "conflict" || r1.Reason != "timeout" || r1.WinPath != "srflx_v4" {
		t.Fatalf("client-ok/host-fail conflict mismatch: %+v", r1)
	}
	if r1.Client.Outcome != "connected" || r1.Host.Outcome != "failed" || r1.Host.Reason != "timeout" {
		t.Fatalf("client-ok/host-fail peer outcomes not preserved: client=%+v host=%+v", r1.Client, r1.Host)
	}

	r2 := byID[id2[:12]]
	if r2.Outcome != "conflict" || r2.Reason != "sym_hard_timeout" || r2.WinPath != "birthday" {
		t.Fatalf("host-ok/client-fail conflict mismatch: %+v", r2)
	}
	if r2.Host.Outcome != "connected" || r2.Client.Outcome != "failed" || r2.Client.Reason != "sym_hard_timeout" {
		t.Fatalf("host-ok/client-fail peer outcomes not preserved: client=%+v host=%+v", r2.Client, r2.Host)
	}

	r3 := byID[id3[:12]]
	if r3.Outcome != "failed" || r3.Reason != "timeout" {
		t.Fatalf("both-fail mismatch: %+v", r3)
	}

	// Verify stats: 5 total = 1 OK (single-peer host ok) + 3 Failed (2 conflicts + 1 both-fail) + 1 Cancelled.
	logger.flushStats(now)
	if len(statsLines) != 1 {
		t.Fatalf("expected 1 stats line, got %d", len(statsLines))
	}
	var sum punchStatsSummary
	if err := json.Unmarshal([]byte(statsLines[0]), &sum); err != nil {
		t.Fatalf("unmarshal stats: %v", err)
	}
	if sum.Total != 5 || sum.OK != 1 || sum.Failed != 3 || sum.Cancelled != 1 {
		t.Fatalf("expected total=5 ok=1 failed=3 cancelled=1, got %+v", sum)
	}
	if sum.ByProto["v3"] == nil || sum.ByProto["v3"].OK != 1 || sum.ByProto["v3"].Failed != 3 || sum.ByProto["v3"].Cancelled != 1 {
		t.Fatalf("unexpected byProto[v3] counts: %+v", sum.ByProto["v3"])
	}
}

func TestPunchAuditSanitizationAndEnumAllowlisting(t *testing.T) {
	now := time.Date(2026, 12, 17, 12, 0, 0, 0, time.UTC)
	cap := &auditCapture{}
	s, d, owner, hostID, room, cert := setupPunchTestEnv(t, &now, cap.logger(false, "", 0, func() time.Time { return now }))

	callID := strings.Repeat("f", 32)
	cTicket := openTestCall(t, s, d, room, cert, callID, "203.0.113.10", now)
	hTicket := pollHostTicket(t, s, d, owner, hostID, cert, "198.51.100.20")

	sendV3Signal(t, s, d, cTicket, callID, "203.0.113.10", makeEnvelopePayload(t, "hello", 1, "P1", map[string]any{
		"nat": map[string]any{
			"v4Kind":     "custom_evil_nat\nline2",
			"v4PortHint": "bogus_pool",
		},
	}))
	sendV3Signal(t, s, d, cTicket, callID, "203.0.113.10", makeEnvelopePayload(t, "stage_sync", 2, "P2", map[string]any{
		"stage": 1, "mode": "untrusted_mode",
	}))
	sendV3Signal(t, s, d, cTicket, callID, "203.0.113.10", makeEnvelopePayload(t, "punch_report", 3, "P3", map[string]any{
		"outcome":    "arbitrary_outcome_payload",
		"winPath":    "arbitrary_win_path",
		"failReason": "arbitrary_fail_reason",
		"failDetail": "dial 203.0.113.42:51820\r\npeer=[2001:db8::1]:443\x07 v6=2001:db8:abcd::56 token=supersecret123 Bearer mysecrettoken " + strings.Repeat("Z", 40),
		"localNat":   "evil_local_nat",
		"remoteNat":  "evil_remote_nat",
	}))
	sendV3Signal(t, s, d, hTicket, callID, "198.51.100.20", makeEnvelopePayload(t, "punch_report", 1, "P4", map[string]any{
		"outcome": "failed", "failReason": "timeout",
	}))

	recs, lines := cap.snapshot()
	if len(recs) != 1 {
		t.Fatalf("expected 1 record, got %d", len(recs))
	}
	rec := recs[0]
	if rec.Outcome != "other" {
		t.Fatalf("expected non-allowlisted outcome normalized to other, got %q", rec.Outcome)
	}
	if rec.WinPath != "other" || rec.Reason != "other" {
		t.Fatalf("expected non-allowlisted winPath/reason normalized to other, got winPath=%q reason=%q", rec.WinPath, rec.Reason)
	}
	if rec.Client.NatKind != "other" || rec.Client.PortPool != "other" || rec.Host.NatKind != "other" {
		t.Fatalf("expected non-allowlisted nat/portPool normalized to other, got client=%+v host=%+v", rec.Client, rec.Host)
	}
	if len(rec.Modes) != 1 || rec.Modes[0] != "other" {
		t.Fatalf("expected non-allowlisted mode normalized to other, got %v", rec.Modes)
	}
	for _, forbidden := range []string{"203.0.113.42", "51820", "2001:db8", "\n", "\r", "\x07", "supersecret123", "mysecrettoken", strings.Repeat("Z", 40)} {
		if strings.Contains(rec.Detail, forbidden) || strings.Contains(lines[0], forbidden) {
			t.Fatalf("forbidden substring %q leaked in detail=%q line=%s", forbidden, rec.Detail, lines[0])
		}
	}
	if !strings.Contains(rec.Detail, "<ip>") || !strings.Contains(rec.Detail, "<redacted>") {
		t.Fatalf("expected redaction markers in detail, got %q", rec.Detail)
	}

	// Verify UTF-8 rune-safe truncation (multi-byte CJK characters must never be split mid-rune).
	longUTF8 := strings.Repeat("打洞失败", 80)
	truncated := sanitizeDiagText(longUTF8)
	if !utf8.ValidString(truncated) {
		t.Fatalf("truncated diag text is not valid UTF-8: %q", truncated)
	}
	if utf8.RuneCountInString(truncated) != maxDiagTextLen {
		t.Fatalf("expected %d runes, got %d", maxDiagTextLen, utf8.RuneCountInString(truncated))
	}
}

func TestPunchStatsNotJoinedDoesNotPolluteUnknown(t *testing.T) {
	now := time.Date(2026, 12, 22, 1, 0, 0, 0, time.UTC)
	cap := &auditCapture{}
	var statsLines []string
	logger := cap.logger(false, "", 0, func() time.Time { return now })
	logger.statsInterval = 5 * time.Minute
	logger.emitStatsLog = func(line string) {
		statsLines = append(statsLines, line)
	}
	s, d, _, _, room, cert := setupPunchTestEnv(t, &now, logger)

	id := strings.Repeat("f", 32)
	cTicket := openTestCall(t, s, d, room, cert, id, "203.0.113.50", now)
	sendV3Signal(t, s, d, cTicket, id, "203.0.113.50", makeEnvelopePayload(t, "hello", 1, "P1", map[string]any{
		"nat": map[string]any{"v4Kind": "sym_hard", "v4Delta": 0, "v4PortHint": "full"},
	}))
	sendV3Signal(t, s, d, cTicket, id, "203.0.113.50", makeEnvelopePayload(t, "punch_report", 2, "P2", map[string]any{
		"outcome": "failed", "stage": 0, "failReason": "timeout", "localNat": "sym_hard",
	}))

	now = now.Add(punchReportGrace + time.Second)
	s.PruneExpired(now)
	logger.flushStats(now)

	if len(statsLines) != 1 {
		t.Fatalf("expected 1 stats line, got %d", len(statsLines))
	}
	var sum punchStatsSummary
	if err := json.Unmarshal([]byte(statsLines[0]), &sum); err != nil {
		t.Fatalf("unmarshal stats: %v", err)
	}
	if got := sum.ByNatPair["sym_hard->not_joined"]; got == nil || got.Failed != 1 {
		t.Fatalf("expected sym_hard->not_joined failed=1, got %+v (all=%+v)", got, sum.ByNatPair)
	}
	if _, leaked := sum.ByNatPair["sym_hard->unknown"]; leaked {
		t.Fatalf("not_joined host must not be bucketed under sym_hard->unknown: %+v", sum.ByNatPair)
	}
}
