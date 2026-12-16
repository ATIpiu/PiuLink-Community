package main

import (
	"encoding/json"
	"log"
	"net"
	"net/netip"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"time"
)

const (
	defaultPunchLogMaxBytes      int64 = 20 * 1024 * 1024 // 20 MiB per day file
	defaultPunchLogRetentionDays int   = 7
	punchReportGrace                   = 5 * time.Second
	maxDiagTextLen                     = 160
)

type punchAuditRecord struct {
	Timestamp         string           `json:"ts"`
	CallID            string           `json:"callId"`
	Protocol          string           `json:"proto"`
	Outcome           string           `json:"outcome"`
	Reason            string           `json:"reason,omitempty"`
	Detail            string           `json:"detail,omitempty"`
	Stage             *int             `json:"stage,omitempty"`
	Modes             []string         `json:"modes,omitempty"`
	DurationMs        int64            `json:"ms"`
	SamePublicIP      *bool            `json:"sameIp,omitempty"`
	SamePublicSlash24 *bool            `json:"same24,omitempty"`
	Client            punchPeerSummary `json:"client"`
	Host              punchPeerSummary `json:"host"`
}

type punchPeerSummary struct {
	PeerIP      string               `json:"ip,omitempty"`
	NotJoined   bool                 `json:"notJoined,omitempty"`
	RttMs       *uint32              `json:"rttMs,omitempty"`
	NatKind     string               `json:"nat,omitempty"`
	Delta       int                  `json:"delta,omitempty"`
	PortPool    string               `json:"pool,omitempty"`
	V6          *bool                `json:"v6,omitempty"`
	Upnp        *bool                `json:"upnp,omitempty"`
	Candidates  *punchCandidateStats `json:"cands,omitempty"`
	PrivateNets []string             `json:"priv,omitempty"`
}

type punchNatSummary struct {
	V4Kind      string `json:"v4Kind,omitempty"`
	V4Delta     int    `json:"v4Delta"`
	V4PortHint  string `json:"v4PortHint,omitempty"`
	V6Reachable bool   `json:"v6Reachable"`
	UpnpMapped  bool   `json:"upnpMapped"`
}

type punchCandidateStats struct {
	LanV4   int `json:"lan4,omitempty"`
	UpnpV4  int `json:"upnp4,omitempty"`
	SrflxV4 int `json:"srflx4,omitempty"`
	V6      int `json:"v6,omitempty"`
}

type punchReportPayload struct {
	Outcome     string `json:"outcome,omitempty"`
	Stage       *int   `json:"stage,omitempty"`
	DurationMs  *int64 `json:"durationMs,omitempty"`
	WinPath     string `json:"winPath,omitempty"`
	FailReason  string `json:"failReason,omitempty"`
	FailDetail  string `json:"failDetail,omitempty"`
	LocalNat    string `json:"localNat,omitempty"`
	RemoteNat   string `json:"remoteNat,omitempty"`
	LocalDelta  *int   `json:"localDelta,omitempty"`
	RemoteDelta *int   `json:"remoteDelta,omitempty"`
	LocalV6     *bool  `json:"localV6,omitempty"`
	RemoteV6    *bool  `json:"remoteV6,omitempty"`
	LocalUpnp   *bool  `json:"localUpnp,omitempty"`
	RemoteUpnp  *bool  `json:"remoteUpnp,omitempty"`
}

type punchPeerDiag struct {
	rawPeerIP   netip.Addr
	v2Seen      bool
	v3Seen      bool
	signalRttMs *uint32
	nat         *punchNatSummary
	candidates  *punchCandidateStats
	privateNets map[string]bool
	report      *punchReportPayload
}

type punchCallDiag struct {
	createdAt  time.Time
	modes      []string
	modeSeen   map[string]bool
	peers      [2]punchPeerDiag
	flushAfter time.Time
	flushed    bool
}

type punchAuditLogger struct {
	mu            sync.Mutex
	path          string
	fullIP        bool
	maxBytes      int64
	retentionDays int
	lastPruneDay  string
	now           func() time.Time
	emitStdLog    func(line string)
}

var defaultPunchLogger = newPunchAuditLoggerFromEnv()

func newPunchAuditLoggerFromEnv() *punchAuditLogger {
	fullIPRaw := strings.TrimSpace(strings.ToLower(os.Getenv("PIULINK_PUNCH_LOG_FULL_IP")))
	return &punchAuditLogger{
		path:          strings.TrimSpace(os.Getenv("PIULINK_PUNCH_LOG_PATH")),
		fullIP:        fullIPRaw == "1" || fullIPRaw == "true",
		maxBytes:      defaultPunchLogMaxBytes,
		retentionDays: defaultPunchLogRetentionDays,
		now:           time.Now,
	}
}

func (l *punchAuditLogger) useFullIP() bool {
	if l == nil {
		return false
	}
	l.mu.Lock()
	defer l.mu.Unlock()
	return l.fullIP
}

func shouldDropAuditRecord(rec punchAuditRecord) bool {
	if isSuccessOutcome(rec.Outcome) || isCancelledOutcome(rec.Outcome) {
		return true
	}
	// Legacy v2 calls do not send punch_report; if both sides exchanged ICE, do not treat expiry as failure.
	if rec.Outcome == "v2_completed_or_expired" {
		return true
	}
	return false
}

func (l *punchAuditLogger) emit(rec punchAuditRecord) {
	if l == nil || shouldDropAuditRecord(rec) {
		return
	}
	encoded, err := json.Marshal(rec)
	if err != nil {
		log.Printf("punch_audit marshal error: %v", err)
		return
	}
	line := string(encoded)

	l.mu.Lock()
	stdLog := l.emitStdLog
	path := l.path
	maxBytes := l.maxBytes
	if maxBytes <= 0 {
		maxBytes = defaultPunchLogMaxBytes
	}
	retention := l.retentionDays
	if retention <= 0 {
		retention = defaultPunchLogRetentionDays
	}
	nowFn := l.now
	if nowFn == nil {
		nowFn = time.Now
	}
	now := nowFn().UTC()
	if stdLog != nil {
		stdLog(line)
	} else {
		log.Printf("punch_audit %s", line)
	}
	if path != "" {
		dailyPath := dailyLogPath(path, now)
		if err := appendJSONLWithRotation(dailyPath, append(encoded, '\n'), maxBytes); err != nil {
			log.Printf("punch_audit file write error (%s): %v", dailyPath, err)
		}
		today := now.Format("2006-01-02")
		if l.lastPruneDay != today {
			l.lastPruneDay = today
			pruneOldDailyLogs(path, now, retention)
		}
	}
	l.mu.Unlock()
}

func splitLogBase(basePath string) (dir, stem, ext string) {
	dir = filepath.Dir(basePath)
	base := filepath.Base(basePath)
	ext = filepath.Ext(base)
	stem = strings.TrimSuffix(base, ext)
	if stem == "" {
		stem = base
		ext = ""
	}
	return dir, stem, ext
}

func dailyLogPath(basePath string, now time.Time) string {
	dir, stem, ext := splitLogBase(basePath)
	name := stem + "-" + now.UTC().Format("2006-01-02") + ext
	if dir == "" || dir == "." {
		return name
	}
	return filepath.Join(dir, name)
}

func pruneOldDailyLogs(basePath string, now time.Time, retentionDays int) {
	if retentionDays <= 0 {
		return
	}
	dir, stem, ext := splitLogBase(basePath)
	entries, err := os.ReadDir(dir)
	if err != nil {
		return
	}
	// Keep today and the previous (retentionDays - 1) days => exactly retentionDays calendar days.
	cutoffDate := time.Date(now.Year(), now.Month(), now.Day(), 0, 0, 0, 0, time.UTC).
		AddDate(0, 0, -(retentionDays - 1))
	prefix := stem + "-"
	for _, entry := range entries {
		if entry.IsDir() {
			continue
		}
		name := entry.Name()
		if !strings.HasPrefix(name, prefix) {
			continue
		}
		rest := strings.TrimPrefix(name, prefix)
		if len(rest) < len("2006-01-02") {
			continue
		}
		dateStr := rest[:len("2006-01-02")]
		suffix := rest[len("2006-01-02"):]
		if suffix != ext && suffix != ext+".1" {
			continue
		}
		day, err := time.Parse("2006-01-02", dateStr)
		if err != nil {
			continue
		}
		if day.Before(cutoffDate) {
			_ = os.Remove(filepath.Join(dir, name))
		}
	}
}

func appendJSONLWithRotation(path string, line []byte, maxBytes int64) error {
	dir := filepath.Dir(path)
	if dir != "" && dir != "." {
		if err := os.MkdirAll(dir, 0o755); err != nil {
			return err
		}
	}
	if info, err := os.Stat(path); err == nil && info.Size()+int64(len(line)) > maxBytes && info.Size() > 0 {
		backup := path + ".1"
		_ = os.Remove(backup)
		if err := os.Rename(path, backup); err != nil {
			return err
		}
	}
	f, err := os.OpenFile(path, os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0o644)
	if err != nil {
		return err
	}
	_, writeErr := f.Write(line)
	closeErr := f.Close()
	if writeErr != nil {
		return writeErr
	}
	return closeErr
}

func (s *punchState) auditLogger() *punchAuditLogger {
	if s.logger != nil {
		return s.logger
	}
	return defaultPunchLogger
}

func (s *punchState) emitAudit(rec punchAuditRecord) {
	s.auditLogger().emit(rec)
}

func (s *punchState) emitAudits(recs []punchAuditRecord) {
	logger := s.auditLogger()
	for _, rec := range recs {
		logger.emit(rec)
	}
}

func newPunchCallDiag(now time.Time) *punchCallDiag {
	return &punchCallDiag{createdAt: now}
}

func (c *call) ensureDiag(now time.Time) *punchCallDiag {
	if c.diag == nil {
		c.diag = newPunchCallDiag(now)
	}
	return c.diag
}

func parsePeerAddr(raw string) (netip.Addr, bool) {
	trimmed := strings.TrimSpace(raw)
	if trimmed == "" {
		return netip.Addr{}, false
	}
	if ip, err := netip.ParseAddr(trimmed); err == nil {
		return ip.Unmap(), true
	}
	if host, _, err := net.SplitHostPort(trimmed); err == nil {
		if ip, err := netip.ParseAddr(host); err == nil {
			return ip.Unmap(), true
		}
	}
	return netip.Addr{}, false
}

func formatPeerIP(ip netip.Addr, fullIP bool) string {
	if !ip.IsValid() {
		return ""
	}
	ip = ip.Unmap()
	if fullIP {
		return ip.String()
	}
	if ip.Is4() {
		return netip.PrefixFrom(ip, 24).Masked().String()
	}
	return netip.PrefixFrom(ip, 48).Masked().String()
}

func classifyPrivateNet(ip netip.Addr) string {
	if !ip.IsValid() {
		return ""
	}
	ip = ip.Unmap()
	if !ip.Is4() {
		return ""
	}
	b := ip.As4()
	switch {
	case b[0] == 10:
		return "10.x"
	case b[0] == 172 && b[1] >= 16 && b[1] <= 31:
		return "172.16.x"
	case b[0] == 192 && b[1] == 168:
		return "192.168.x"
	case b[0] == 100 && b[1] >= 64 && b[1] <= 127:
		return "100.64.x"
	default:
		return ""
	}
}

func sanitizeDiagText(s string) string {
	s = strings.TrimSpace(s)
	if len(s) > maxDiagTextLen {
		s = s[:maxDiagTextLen]
	}
	return s
}

func (p *punchPeerDiag) recordIP(raw string) {
	if p.rawPeerIP.IsValid() {
		return
	}
	if ip, ok := parsePeerAddr(raw); ok {
		p.rawPeerIP = ip
	}
}

func (p *punchPeerDiag) addPrivateNet(ip netip.Addr) {
	tag := classifyPrivateNet(ip)
	if tag == "" {
		return
	}
	if p.privateNets == nil {
		p.privateNets = map[string]bool{}
	}
	p.privateNets[tag] = true
}

func (p *punchPeerDiag) ensureCandidates() *punchCandidateStats {
	if p.candidates == nil {
		p.candidates = &punchCandidateStats{}
	}
	return p.candidates
}

func (c *call) recordPeerIP(role int, peerHeader string, now time.Time) {
	if role != 0 && role != 1 {
		return
	}
	d := c.ensureDiag(now)
	d.peers[role].recordIP(peerHeader)
}

func (c *call) recordHostOfferDelivered(peerHeader string, now time.Time) {
	d := c.ensureDiag(now)
	d.peers[1].recordIP(peerHeader)
}

func (c *call) recordV2Exchange(role int, peerHeader string, info *iceInfo, first bool, now time.Time) {
	if role != 0 && role != 1 {
		return
	}
	d := c.ensureDiag(now)
	p := &d.peers[role]
	p.recordIP(peerHeader)
	p.v2Seen = true
	if !first || info == nil {
		return
	}
	stats := p.ensureCandidates()
	for _, cand := range info.Candidates {
		fields := strings.Fields(cand)
		if len(fields) < 8 {
			continue
		}
		ip, err := netip.ParseAddr(fields[4])
		if err != nil {
			continue
		}
		ip = ip.Unmap()
		p.addPrivateNet(ip)
		switch strings.ToLower(fields[7]) {
		case "host":
			if ip.Is4() {
				stats.LanV4++
			} else {
				stats.V6++
			}
		case "srflx":
			if ip.Is4() {
				stats.SrflxV4++
			} else {
				stats.V6++
			}
		}
		for i := 8; i+1 < len(fields); i++ {
			if fields[i] == "raddr" {
				if raddr, err := netip.ParseAddr(fields[i+1]); err == nil {
					p.addPrivateNet(raddr)
				}
				break
			}
		}
	}
}

type signalEnvelopeMeta struct {
	Type string          `json:"type"`
	Body json.RawMessage `json:"body"`
}

type helloSignalBody struct {
	Nat         *punchNatSummary `json:"nat"`
	SignalRttMs *uint32          `json:"signalRttMs"`
	Candidates  []struct {
		Kind string `json:"kind"`
		Addr string `json:"addr"`
	} `json:"candidates"`
}

type candidatesSignalBody struct {
	Candidates []struct {
		Kind string `json:"kind"`
		Addr string `json:"addr"`
	} `json:"candidates"`
}

type stageSyncSignalBody struct {
	Stage *int   `json:"stage"`
	Mode  string `json:"mode"`
}

func decodeSignalBody(raw json.RawMessage) ([]byte, bool) {
	trimmed := strings.TrimSpace(string(raw))
	if trimmed == "" || trimmed == "null" {
		return nil, false
	}
	if trimmed[0] == '"' {
		var inner string
		if err := json.Unmarshal(raw, &inner); err != nil {
			return nil, false
		}
		inner = strings.TrimSpace(inner)
		if inner == "" || inner[0] != '{' {
			return nil, false
		}
		return []byte(inner), true
	}
	if trimmed[0] == '{' {
		return []byte(trimmed), true
	}
	return nil, false
}

func (p *punchPeerDiag) recordV3Candidates(cands []struct {
	Kind string `json:"kind"`
	Addr string `json:"addr"`
}) {
	if len(cands) == 0 {
		return
	}
	stats := p.ensureCandidates()
	for _, cand := range cands {
		switch strings.ToLower(strings.TrimSpace(cand.Kind)) {
		case "lan_v4":
			stats.LanV4++
		case "upnp_v4":
			stats.UpnpV4++
		case "srflx_v4":
			stats.SrflxV4++
		case "host_v6", "srflx_v6":
			stats.V6++
		}
		if ip, ok := parsePeerAddr(cand.Addr); ok {
			p.addPrivateNet(ip)
		}
	}
}

func (c *call) recordV3Signal(role int, peerHeader string, rawPayload []byte, now time.Time, fullIP bool) *punchAuditRecord {
	if role != 0 && role != 1 {
		return nil
	}
	d := c.ensureDiag(now)
	p := &d.peers[role]
	p.recordIP(peerHeader)
	p.v3Seen = true

	var env signalEnvelopeMeta
	if err := json.Unmarshal(rawPayload, &env); err != nil {
		return nil
	}
	bodyBytes, hasBody := decodeSignalBody(env.Body)
	switch strings.ToLower(strings.TrimSpace(env.Type)) {
	case "hello":
		if hasBody {
			var body helloSignalBody
			if json.Unmarshal(bodyBytes, &body) == nil {
				if body.Nat != nil {
					natCopy := &punchNatSummary{
						V4Kind:      sanitizeDiagText(body.Nat.V4Kind),
						V4Delta:     body.Nat.V4Delta,
						V4PortHint:  sanitizeDiagText(body.Nat.V4PortHint),
						V6Reachable: body.Nat.V6Reachable,
						UpnpMapped:  body.Nat.UpnpMapped,
					}
					p.nat = natCopy
				}
				if body.SignalRttMs != nil {
					rtt := *body.SignalRttMs
					p.signalRttMs = &rtt
				}
				p.recordV3Candidates(body.Candidates)
			}
		}
	case "candidates":
		if hasBody {
			var body candidatesSignalBody
			if json.Unmarshal(bodyBytes, &body) == nil {
				p.recordV3Candidates(body.Candidates)
			}
		}
	case "stage_sync":
		if hasBody {
			var body stageSyncSignalBody
			if json.Unmarshal(bodyBytes, &body) == nil {
				mode := sanitizeDiagText(body.Mode)
				if mode != "" {
					if d.modeSeen == nil {
						d.modeSeen = map[string]bool{}
					}
					if !d.modeSeen[mode] {
						d.modeSeen[mode] = true
						d.modes = append(d.modes, mode)
					}
				}
			}
		}
	case "punch_report":
		if hasBody {
			var report punchReportPayload
			if json.Unmarshal(bodyBytes, &report) == nil {
				report.Outcome = sanitizeDiagText(report.Outcome)
				report.WinPath = sanitizeDiagText(report.WinPath)
				report.FailReason = sanitizeDiagText(report.FailReason)
				report.FailDetail = sanitizeDiagText(report.FailDetail)
				report.LocalNat = sanitizeDiagText(report.LocalNat)
				report.RemoteNat = sanitizeDiagText(report.RemoteNat)
				p.report = &report
				if d.flushAfter.IsZero() {
					d.flushAfter = now.Add(punchReportGrace)
				}
				if !d.flushed && d.peers[0].report != nil && d.peers[1].report != nil {
					d.flushed = true
					rec := c.buildAuditRecord(now, "both_reports", fullIP)
					return &rec
				}
			}
		}
	}
	return nil
}

func isSuccessOutcome(outcome string) bool {
	switch strings.ToLower(strings.TrimSpace(outcome)) {
	case "ok", "success", "succeeded", "connected", "won":
		return true
	default:
		return false
	}
}

func isCancelledOutcome(outcome string) bool {
	switch strings.ToLower(strings.TrimSpace(outcome)) {
	case "cancelled", "canceled":
		return true
	default:
		return false
	}
}

func (c *call) buildPeerSummary(role int, fullIP bool) punchPeerSummary {
	d := c.diag
	p := &d.peers[role]
	other := &d.peers[1-role]

	var privNets []string
	if len(p.privateNets) > 0 {
		privNets = make([]string, 0, len(p.privateNets))
		for k := range p.privateNets {
			privNets = append(privNets, k)
		}
		sort.Strings(privNets)
	}
	summary := punchPeerSummary{
		PeerIP:      formatPeerIP(p.rawPeerIP, fullIP),
		NotJoined:   !(p.v3Seen || p.v2Seen),
		RttMs:       p.signalRttMs,
		Candidates:  p.candidates,
		PrivateNets: privNets,
	}
	if p.nat != nil {
		summary.NatKind = p.nat.V4Kind
		summary.Delta = p.nat.V4Delta
		summary.PortPool = p.nat.V4PortHint
		v6 := p.nat.V6Reachable
		upnp := p.nat.UpnpMapped
		summary.V6 = &v6
		summary.Upnp = &upnp
	}
	if p.report != nil {
		if summary.NatKind == "" && p.report.LocalNat != "" {
			summary.NatKind = p.report.LocalNat
		}
		if summary.Delta == 0 && p.report.LocalDelta != nil {
			summary.Delta = *p.report.LocalDelta
		}
		if summary.V6 == nil && p.report.LocalV6 != nil {
			v := *p.report.LocalV6
			summary.V6 = &v
		}
		if summary.Upnp == nil && p.report.LocalUpnp != nil {
			v := *p.report.LocalUpnp
			summary.Upnp = &v
		}
	}
	if other.report != nil {
		if summary.NatKind == "" && other.report.RemoteNat != "" {
			summary.NatKind = other.report.RemoteNat
		}
		if summary.Delta == 0 && other.report.RemoteDelta != nil {
			summary.Delta = *other.report.RemoteDelta
		}
		if summary.V6 == nil && other.report.RemoteV6 != nil {
			v := *other.report.RemoteV6
			summary.V6 = &v
		}
		if summary.Upnp == nil && other.report.RemoteUpnp != nil {
			v := *other.report.RemoteUpnp
			summary.Upnp = &v
		}
	}
	return summary
}

func (c *call) buildAuditRecord(now time.Time, _ string, fullIP bool) punchAuditRecord {
	d := c.ensureDiag(now)
	client := c.buildPeerSummary(0, fullIP)
	host := c.buildPeerSummary(1, fullIP)

	anyV3 := d.peers[0].v3Seen || d.peers[1].v3Seen || c.v3Seen[0] || c.v3Seen[1]
	anyV2 := d.peers[0].v2Seen || d.peers[1].v2Seen || c.ice[0] != nil || c.ice[1] != nil
	protocol := "none"
	switch {
	case anyV3 && anyV2:
		protocol = "mixed"
	case anyV3:
		protocol = "v3"
	case anyV2:
		protocol = "v2"
	}

	durationMs := now.Sub(d.createdAt).Milliseconds()
	if durationMs < 0 {
		durationMs = 0
	}

	shortID := c.offer.ID
	if len(shortID) > 12 {
		shortID = shortID[:12]
	}

	rec := punchAuditRecord{
		Timestamp:  now.UTC().Format(time.RFC3339),
		CallID:     shortID,
		Protocol:   protocol,
		DurationMs: durationMs,
		Modes:      append([]string(nil), d.modes...),
		Client:     client,
		Host:       host,
	}

	ip0, ip1 := d.peers[0].rawPeerIP, d.peers[1].rawPeerIP
	if ip0.IsValid() && ip1.IsValid() {
		sameIP := ip0 == ip1
		rec.SamePublicIP = &sameIP
		if ip0.Is4() && ip1.Is4() {
			same24 := netip.PrefixFrom(ip0, 24).Masked() == netip.PrefixFrom(ip1, 24).Masked()
			rec.SamePublicSlash24 = &same24
		}
	}

	cr, hr := d.peers[0].report, d.peers[1].report
	if cr != nil || hr != nil {
		primary, secondary := cr, hr
		if primary == nil ||
			(!isSuccessOutcome(primary.Outcome) && secondary != nil && isSuccessOutcome(secondary.Outcome)) ||
			(isCancelledOutcome(primary.Outcome) && secondary != nil && !isCancelledOutcome(secondary.Outcome)) {
			primary, secondary = secondary, primary
		}
		if primary != nil {
			rec.Outcome = primary.Outcome
			rec.Reason = primary.FailReason
			rec.Detail = primary.FailDetail
			rec.Stage = primary.Stage
			if primary.DurationMs != nil && *primary.DurationMs >= 0 {
				rec.DurationMs = *primary.DurationMs
			}
		}
		if secondary != nil {
			if rec.Outcome == "" {
				rec.Outcome = secondary.Outcome
			}
			if rec.Reason == "" {
				rec.Reason = secondary.FailReason
			}
			if rec.Detail == "" {
				rec.Detail = secondary.FailDetail
			}
			if rec.Stage == nil {
				rec.Stage = secondary.Stage
			}
		}
		if rec.Outcome == "" {
			rec.Outcome = "reported_unknown"
		}
	} else {
		hostJoined := d.peers[1].v3Seen || d.peers[1].v2Seen || c.v3Seen[1] || c.ice[1] != nil
		switch {
		case !hostJoined:
			rec.Outcome = "host_never_joined"
		case anyV3:
			rec.Outcome = "v3_expired_no_report"
		case anyV2:
			rec.Outcome = "v2_completed_or_expired"
		default:
			rec.Outcome = "host_never_joined"
		}
	}

	return rec
}
