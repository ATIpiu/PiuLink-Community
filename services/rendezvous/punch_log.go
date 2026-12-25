package main

import (
	"encoding/json"
	"log"
	"net"
	"net/netip"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
	"sync"
	"time"
	"unicode"
)

const (
	defaultPunchLogMaxBytes      int64 = 20 * 1024 * 1024 // 20 MiB per day file
	defaultPunchLogRetentionDays int   = 7
	defaultPunchStatsInterval          = 10 * time.Minute
	punchReportGrace                   = 5 * time.Second
	maxDiagTextLen                     = 256
)

type punchAuditRecord struct {
	Timestamp         string           `json:"ts"`
	CallID            string           `json:"callId"`
	Protocol          string           `json:"proto"`
	Outcome           string           `json:"outcome"`
	WinPath           string           `json:"winPath,omitempty"`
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

type punchOutcomeCounts struct {
	OK        int `json:"ok,omitempty"`
	Failed    int `json:"failed,omitempty"`
	Cancelled int `json:"cancelled,omitempty"`
	Expired   int `json:"expired,omitempty"`
	Other     int `json:"other,omitempty"`
}

type punchStatsSummary struct {
	Timestamp            string                         `json:"ts"`
	WindowStart          string                         `json:"windowStart"`
	WindowSec            int64                          `json:"windowSec"`
	Total                int                            `json:"total"`
	OK                   int                            `json:"ok"`
	Failed               int                            `json:"failed"`
	Cancelled            int                            `json:"cancelled"`
	HostNeverJoined      int                            `json:"hostNeverJoined"`
	V3ExpiredNoReport    int                            `json:"v3ExpiredNoReport"`
	V2CompletedOrExpired int                            `json:"v2CompletedOrExpired"`
	Other                int                            `json:"other"`
	ByProto              map[string]*punchOutcomeCounts `json:"byProto,omitempty"`
	ByNatPair            map[string]*punchOutcomeCounts `json:"byNatPair,omitempty"`
	ByWinPath            map[string]int                 `json:"byWinPath,omitempty"`
	ByStageOK            map[string]int                 `json:"byStageOk,omitempty"`
	ByStageFail          map[string]int                 `json:"byStageFail,omitempty"`
}

type punchStatsBucket struct {
	windowStart          time.Time
	total                int
	ok                   int
	failed               int
	cancelled            int
	hostNeverJoined      int
	v3ExpiredNoReport    int
	v2CompletedOrExpired int
	other                int
	byProto              map[string]*punchOutcomeCounts
	byNatPair            map[string]*punchOutcomeCounts
	byWinPath            map[string]int
	byStageOK            map[string]int
	byStageFail          map[string]int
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
	EgressCount int                  `json:"egressCount,omitempty"`
	Candidates  *punchCandidateStats `json:"cands,omitempty"`
	PrivateNets []string             `json:"priv,omitempty"`
	Outcome     string               `json:"outcome,omitempty"`
	Reason      string               `json:"reason,omitempty"`
}

type punchNatSummary struct {
	V4Kind      string `json:"v4Kind,omitempty"`
	V4Delta     int    `json:"v4Delta"`
	V4PortHint  string `json:"v4PortHint,omitempty"`
	V6Reachable bool   `json:"v6Reachable"`
	UpnpMapped  bool   `json:"upnpMapped"`
	EgressCount int    `json:"egressCount,omitempty"`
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
	mu                sync.Mutex
	path              string
	statsPath         string
	statsInterval     time.Duration
	stats             *punchStatsBucket
	lastStatsPruneDay string
	fullIP            bool
	maxBytes          int64
	retentionDays     int
	lastPruneDay      string
	now               func() time.Time
	emitStdLog        func(line string)
	emitStatsLog      func(line string)
}

var defaultPunchLogger = newPunchAuditLoggerFromEnv()

func newPunchAuditLoggerFromEnv() *punchAuditLogger {
	fullIPRaw := strings.TrimSpace(strings.ToLower(os.Getenv("PIULINK_PUNCH_LOG_FULL_IP")))
	auditPath := strings.TrimSpace(os.Getenv("PIULINK_PUNCH_LOG_PATH"))
	statsPath := strings.TrimSpace(os.Getenv("PIULINK_PUNCH_STATS_PATH"))
	if statsPath == "" && auditPath != "" {
		statsPath = deriveStatsPath(auditPath)
	}
	return &punchAuditLogger{
		path:          auditPath,
		statsPath:     statsPath,
		statsInterval: defaultPunchStatsInterval,
		fullIP:        fullIPRaw == "1" || fullIPRaw == "true",
		maxBytes:      defaultPunchLogMaxBytes,
		retentionDays: defaultPunchLogRetentionDays,
		now:           time.Now,
	}
}

func deriveStatsPath(auditPath string) string {
	dir, _, ext := splitLogBase(auditPath)
	if ext == "" {
		ext = ".jsonl"
	}
	name := "punch-stats" + ext
	if dir == "" || dir == "." {
		return name
	}
	return filepath.Join(dir, name)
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
	if l == nil {
		return
	}

	l.mu.Lock()
	nowFn := l.now
	if nowFn == nil {
		nowFn = time.Now
	}
	now := nowFn().UTC()
	l.recordStatsLocked(rec, now)
	if l == defaultPunchLogger {
		defaultUsageStats.RecordPunchOutcome(rec, now)
	}
	if l.shouldFlushStatsLocked(now) {
		l.flushStatsLocked(now)
	}
	if shouldDropAuditRecord(rec) {
		l.mu.Unlock()
		return
	}
	encoded, err := json.Marshal(rec)
	if err != nil {
		l.mu.Unlock()
		log.Printf("punch_audit marshal error: %v", err)
		return
	}
	line := string(encoded)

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

func (l *punchAuditLogger) maybeFlushStats(now time.Time) {
	if l == nil {
		return
	}
	now = now.UTC()
	l.mu.Lock()
	if l.shouldFlushStatsLocked(now) {
		l.flushStatsLocked(now)
	}
	l.mu.Unlock()
}

func (l *punchAuditLogger) flushStats(now time.Time) {
	if l == nil {
		return
	}
	l.mu.Lock()
	l.flushStatsLocked(now.UTC())
	l.mu.Unlock()
}

func (l *punchAuditLogger) effectiveStatsIntervalLocked() time.Duration {
	if l.statsInterval > 0 {
		return l.statsInterval
	}
	return defaultPunchStatsInterval
}

func (l *punchAuditLogger) effectiveStatsPathLocked() string {
	if l.statsPath != "" {
		return l.statsPath
	}
	if l.path != "" {
		return deriveStatsPath(l.path)
	}
	return ""
}

func (l *punchAuditLogger) shouldFlushStatsLocked(now time.Time) bool {
	if l.stats == nil || l.stats.total == 0 {
		return false
	}
	if now.Format("2006-01-02") != l.stats.windowStart.Format("2006-01-02") {
		return true
	}
	return now.Sub(l.stats.windowStart) >= l.effectiveStatsIntervalLocked()
}

func addOutcomeCount(m map[string]*punchOutcomeCounts, key string, rec punchAuditRecord) {
	c := m[key]
	if c == nil {
		c = &punchOutcomeCounts{}
		m[key] = c
	}
	switch {
	case isSuccessOutcome(rec.Outcome):
		c.OK++
	case isCancelledOutcome(rec.Outcome):
		c.Cancelled++
	case rec.Outcome == "failed" || rec.Outcome == "conflict":
		c.Failed++
	case rec.Outcome == "v3_expired_no_report" || rec.Outcome == "v2_completed_or_expired" || rec.Outcome == "host_never_joined":
		c.Expired++
	default:
		c.Other++
	}
}

func (l *punchAuditLogger) recordStatsLocked(rec punchAuditRecord, now time.Time) {
	if l.stats != nil && l.stats.total > 0 && now.Format("2006-01-02") != l.stats.windowStart.Format("2006-01-02") {
		l.flushStatsLocked(now)
	}
	if l.stats == nil {
		l.stats = &punchStatsBucket{
			windowStart: now,
			byProto:     map[string]*punchOutcomeCounts{},
			byNatPair:   map[string]*punchOutcomeCounts{},
			byWinPath:   map[string]int{},
			byStageOK:   map[string]int{},
			byStageFail: map[string]int{},
		}
	}
	b := l.stats
	b.total++
	switch {
	case isSuccessOutcome(rec.Outcome):
		b.ok++
		if rec.WinPath != "" {
			b.byWinPath[rec.WinPath]++
		}
		if rec.Stage != nil {
			b.byStageOK[stageKey(*rec.Stage)]++
		}
	case isCancelledOutcome(rec.Outcome):
		b.cancelled++
	case rec.Outcome == "failed" || rec.Outcome == "conflict":
		b.failed++
		if rec.Stage != nil {
			b.byStageFail[stageKey(*rec.Stage)]++
		}
	case rec.Outcome == "host_never_joined":
		b.hostNeverJoined++
	case rec.Outcome == "v3_expired_no_report":
		b.v3ExpiredNoReport++
	case rec.Outcome == "v2_completed_or_expired":
		b.v2CompletedOrExpired++
	default:
		b.other++
	}

	protoKey := rec.Protocol
	if protoKey == "" {
		protoKey = "none"
	}
	addOutcomeCount(b.byProto, protoKey, rec)

	cNat := rec.Client.NatKind
	if cNat == "" {
		if rec.Client.NotJoined {
			cNat = "not_joined"
		} else {
			cNat = "unknown"
		}
	}
	hNat := rec.Host.NatKind
	if hNat == "" {
		if rec.Host.NotJoined {
			hNat = "not_joined"
		} else {
			hNat = "unknown"
		}
	}
	addOutcomeCount(b.byNatPair, cNat+"->"+hNat, rec)
}

func stageKey(stage int) string {
	switch stage {
	case 0:
		return "0"
	case 1:
		return "1"
	case 2:
		return "2"
	case 3:
		return "3"
	default:
		return "other"
	}
}

func (l *punchAuditLogger) flushStatsLocked(now time.Time) {
	if l.stats == nil || l.stats.total == 0 {
		return
	}
	b := l.stats
	l.stats = nil

	windowSec := int64(now.Sub(b.windowStart).Seconds())
	if windowSec < 0 {
		windowSec = 0
	}
	summary := punchStatsSummary{
		Timestamp:            now.Format(time.RFC3339),
		WindowStart:          b.windowStart.Format(time.RFC3339),
		WindowSec:            windowSec,
		Total:                b.total,
		OK:                   b.ok,
		Failed:               b.failed,
		Cancelled:            b.cancelled,
		HostNeverJoined:      b.hostNeverJoined,
		V3ExpiredNoReport:    b.v3ExpiredNoReport,
		V2CompletedOrExpired: b.v2CompletedOrExpired,
		Other:                b.other,
		ByProto:              b.byProto,
		ByNatPair:            b.byNatPair,
		ByWinPath:            b.byWinPath,
		ByStageOK:            b.byStageOK,
		ByStageFail:          b.byStageFail,
	}
	encoded, err := json.Marshal(summary)
	if err != nil {
		log.Printf("punch_stats marshal error: %v", err)
		return
	}
	line := string(encoded)
	if l.emitStatsLog != nil {
		l.emitStatsLog(line)
	}
	statsPath := l.effectiveStatsPathLocked()
	if statsPath == "" {
		return
	}
	maxBytes := l.maxBytes
	if maxBytes <= 0 {
		maxBytes = defaultPunchLogMaxBytes
	}
	retention := l.retentionDays
	if retention <= 0 {
		retention = defaultPunchLogRetentionDays
	}
	// Write under the windowStart date so a midnight rollover closes out the prior day's file cleanly.
	dailyPath := dailyLogPath(statsPath, b.windowStart)
	if err := appendJSONLWithRotation(dailyPath, append(encoded, '\n'), maxBytes); err != nil {
		log.Printf("punch_stats file write error (%s): %v", dailyPath, err)
	}
	today := now.Format("2006-01-02")
	if l.lastStatsPruneDay != today {
		l.lastStatsPruneDay = today
		pruneOldDailyLogs(statsPath, now, retention)
	}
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

var (
	reSensitiveKV   = regexp.MustCompile(`(?i)\b(token|ticket|secret|password|passwd|proof|signature|sig|wrapped|key|auth|authorization|cookie)\s*[:=]\s*[^\s,;)\]]+`)
	reBearerToken   = regexp.MustCompile(`(?i)\b(bearer)\s+[^\s,;)\]]+`)
	reBracketedIPv6 = regexp.MustCompile(`\[[0-9a-fA-F:]+(?:%[^\]]+)?\](?::\d{1,5})?`)
	reIPv4          = regexp.MustCompile(`\b(?:\d{1,3}\.){3}\d{1,3}(?::\d{1,5})?\b`)
	reIPv6Candidate = regexp.MustCompile(`[0-9a-fA-F:]{2,}(?:%[0-9A-Za-z._-]+)?`)
	reLongToken     = regexp.MustCompile(`\b[A-Za-z0-9+/_-]{32,}={0,2}\b`)
)

func normalizeOutcome(s string) string {
	v := strings.ToLower(strings.TrimSpace(s))
	if v == "" {
		return ""
	}
	switch v {
	case "ok", "success", "succeeded", "connected", "won",
		"failed", "cancelled", "canceled", "fallback_v2":
		return v
	default:
		return "other"
	}
}

func normalizeWinPath(s string) string {
	v := strings.ToLower(strings.TrimSpace(s))
	if v == "" {
		return ""
	}
	switch v {
	case "v6", "lan_v4", "upnp_v4", "srflx_v4", "predicted", "birthday", "host_v6", "srflx_v6":
		return v
	default:
		return "other"
	}
}

func normalizeFailReason(s string) string {
	v := strings.ToLower(strings.TrimSpace(s))
	if v == "" {
		return ""
	}
	switch v {
	case "timeout", "error", "cancelled", "canceled", "sym_hard_timeout",
		"no_candidates", "signal_error", "socket_error", "nat_incompatible",
		"peer_unreachable", "fallback_v2":
		return v
	default:
		return "other"
	}
}

func normalizeNatKind(s string) string {
	v := strings.ToLower(strings.TrimSpace(s))
	if v == "" {
		return ""
	}
	switch v {
	case "open", "cone", "sym_port_preserve", "sym_easy_inc", "sym_easy_dec",
		"sym_hard", "multi_wan", "unknown":
		return v
	default:
		return "other"
	}
}

func normalizePortPool(s string) string {
	v := strings.ToLower(strings.TrimSpace(s))
	if v == "" {
		return ""
	}
	switch v {
	case "iana49k", "high32k", "full":
		return v
	default:
		return "other"
	}
}

func normalizeSyncMode(s string) string {
	v := strings.ToLower(strings.TrimSpace(s))
	if v == "" {
		return ""
	}
	switch v {
	case "predict_delta", "dual_predict", "birthday_spray":
		return v
	default:
		return "other"
	}
}

func truncateRunes(s string, maxRunes int) string {
	if maxRunes <= 0 {
		return ""
	}
	count := 0
	for i := range s {
		if count == maxRunes {
			return s[:i]
		}
		count++
	}
	return s
}

func sanitizeDiagText(s string) string {
	if s == "" {
		return ""
	}
	var b strings.Builder
	b.Grow(len(s))
	prevSpace := true
	for _, r := range s {
		switch {
		case r == '\r' || r == '\n' || r == '\t' || unicode.IsSpace(r):
			if !prevSpace {
				b.WriteByte(' ')
				prevSpace = true
			}
		case unicode.IsControl(r):
			continue
		default:
			b.WriteRune(r)
			prevSpace = false
		}
	}
	cleaned := strings.TrimSpace(b.String())
	if cleaned == "" {
		return ""
	}
	cleaned = reSensitiveKV.ReplaceAllString(cleaned, "$1=<redacted>")
	cleaned = reBearerToken.ReplaceAllString(cleaned, "$1 <redacted>")
	cleaned = reBracketedIPv6.ReplaceAllString(cleaned, "<ip>")
	cleaned = reIPv4.ReplaceAllString(cleaned, "<ip>")
	cleaned = reIPv6Candidate.ReplaceAllStringFunc(cleaned, func(tok string) string {
		if strings.Count(tok, ":") < 2 {
			return tok
		}
		base := tok
		if idx := strings.IndexByte(base, '%'); idx >= 0 {
			base = base[:idx]
		}
		if ip, err := netip.ParseAddr(base); err == nil && ip.Is6() {
			return "<ip>"
		}
		return tok
	})
	cleaned = reLongToken.ReplaceAllString(cleaned, "<redacted>")
	return truncateRunes(cleaned, maxDiagTextLen)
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

type helloNatPayload struct {
	V4Kind      string            `json:"v4Kind,omitempty"`
	V4Delta     int               `json:"v4Delta"`
	V4PortHint  string            `json:"v4PortHint,omitempty"`
	V6Reachable bool              `json:"v6Reachable"`
	UpnpMapped  bool              `json:"upnpMapped"`
	V4Egress    []json.RawMessage `json:"v4Egress,omitempty"`
}

type helloSignalBody struct {
	Nat         *helloNatPayload `json:"nat"`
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
						V4Kind:      normalizeNatKind(body.Nat.V4Kind),
						V4Delta:     body.Nat.V4Delta,
						V4PortHint:  normalizePortPool(body.Nat.V4PortHint),
						V6Reachable: body.Nat.V6Reachable,
						UpnpMapped:  body.Nat.UpnpMapped,
						EgressCount: len(body.Nat.V4Egress),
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
				mode := normalizeSyncMode(body.Mode)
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
				report.Outcome = normalizeOutcome(report.Outcome)
				report.WinPath = normalizeWinPath(report.WinPath)
				report.FailReason = normalizeFailReason(report.FailReason)
				report.FailDetail = sanitizeDiagText(report.FailDetail)
				report.LocalNat = normalizeNatKind(report.LocalNat)
				report.RemoteNat = normalizeNatKind(report.RemoteNat)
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
		summary.EgressCount = p.nat.EgressCount
	}
	if p.report != nil {
		if p.report.Outcome != "" {
			summary.Outcome = p.report.Outcome
		}
		if p.report.FailReason != "" {
			summary.Reason = p.report.FailReason
		}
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
		if cr != nil && hr != nil && isSuccessOutcome(cr.Outcome) != isSuccessOutcome(hr.Outcome) {
			okReport, failReport := cr, hr
			if !isSuccessOutcome(cr.Outcome) {
				okReport, failReport = hr, cr
			}
			rec.Outcome = "conflict"
			rec.Reason = failReport.FailReason
			if rec.Reason == "" {
				rec.Reason = okReport.FailReason
			}
			rec.Detail = failReport.FailDetail
			if rec.Detail == "" {
				rec.Detail = okReport.FailDetail
			}
			rec.WinPath = okReport.WinPath
			if rec.WinPath == "" {
				rec.WinPath = failReport.WinPath
			}
			rec.Stage = failReport.Stage
			if rec.Stage == nil {
				rec.Stage = okReport.Stage
			}
			if failReport.DurationMs != nil && *failReport.DurationMs >= 0 {
				rec.DurationMs = *failReport.DurationMs
			} else if okReport.DurationMs != nil && *okReport.DurationMs >= 0 {
				rec.DurationMs = *okReport.DurationMs
			}
		} else {
			primary, secondary := cr, hr
			if primary == nil ||
				(isCancelledOutcome(primary.Outcome) && secondary != nil && !isCancelledOutcome(secondary.Outcome)) {
				primary, secondary = secondary, primary
			}
			if primary != nil {
				rec.Outcome = primary.Outcome
				rec.WinPath = primary.WinPath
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
				if rec.WinPath == "" {
					rec.WinPath = secondary.WinPath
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
