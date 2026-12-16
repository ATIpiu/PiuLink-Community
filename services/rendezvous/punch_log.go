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
	defaultPunchLogMaxBytes int64 = 20 * 1024 * 1024 // 20 MiB
	punchReportGrace              = 5 * time.Second
	maxDiagTextLen                = 256
)

type punchAuditRecord struct {
	Timestamp          string           `json:"ts"`
	CallID             string           `json:"callId"`
	Protocol           string           `json:"protocol"`
	Outcome            string           `json:"outcome"`
	FlushReason        string           `json:"flushReason"`
	DurationMs         int64            `json:"durationMs"`
	WinPath            string           `json:"winPath,omitempty"`
	FailReason         string           `json:"failReason,omitempty"`
	FailDetail         string           `json:"failDetail,omitempty"`
	FinalStage         *int             `json:"finalStage,omitempty"`
	SamePublicIP       *bool            `json:"samePublicIp,omitempty"`
	SamePublicSlash24  *bool            `json:"samePublicSlash24,omitempty"`
	HostOfferDelivered bool             `json:"hostOfferDelivered"`
	PunchWinSeen       bool             `json:"punchWinSeen,omitempty"`
	Stages             []int            `json:"stages,omitempty"`
	Modes              []string         `json:"modes,omitempty"`
	Client             punchPeerSummary `json:"client"`
	Host               punchPeerSummary `json:"host"`
}

type punchPeerSummary struct {
	PeerIP      string               `json:"peerIp,omitempty"`
	Joined      bool                 `json:"joined"`
	Protocol    string               `json:"protocol,omitempty"`
	SignalCount int                  `json:"signalCount,omitempty"`
	SignalRttMs *uint32              `json:"signalRttMs,omitempty"`
	Nat         *punchNatSummary     `json:"nat,omitempty"`
	Candidates  *punchCandidateStats `json:"candidates,omitempty"`
	PrivateNets []string             `json:"privateNets,omitempty"`
	Report      *punchReportPayload  `json:"report,omitempty"`
}

type punchNatSummary struct {
	V4Kind      string `json:"v4Kind,omitempty"`
	V4Delta     int    `json:"v4Delta"`
	V4PortHint  string `json:"v4PortHint,omitempty"`
	V6Reachable bool   `json:"v6Reachable"`
	UpnpMapped  bool   `json:"upnpMapped"`
}

type punchCandidateStats struct {
	LanV4     int `json:"lan_v4,omitempty"`
	UpnpV4    int `json:"upnp_v4,omitempty"`
	SrflxV4   int `json:"srflx_v4,omitempty"`
	HostV6    int `json:"host_v6,omitempty"`
	SrflxV6   int `json:"srflx_v6,omitempty"`
	V2HostV4  int `json:"v2_host_v4,omitempty"`
	V2SrflxV4 int `json:"v2_srflx_v4,omitempty"`
	V2HostV6  int `json:"v2_host_v6,omitempty"`
	V2SrflxV6 int `json:"v2_srflx_v6,omitempty"`
	Total     int `json:"total"`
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
	signalCount int
	signalRttMs *uint32
	nat         *punchNatSummary
	candidates  *punchCandidateStats
	privateNets map[string]bool
	report      *punchReportPayload
}

type punchCallDiag struct {
	createdAt          time.Time
	hostOfferDelivered bool
	punchWinSeen       bool
	stages             []int
	stageSeen          map[int]bool
	modes              []string
	modeSeen           map[string]bool
	peers              [2]punchPeerDiag
	flushAfter         time.Time
	flushed            bool
}

type punchAuditLogger struct {
	mu         sync.Mutex
	path       string
	fullIP     bool
	maxBytes   int64
	emitStdLog func(line string)
}

var defaultPunchLogger = newPunchAuditLoggerFromEnv()

func newPunchAuditLoggerFromEnv() *punchAuditLogger {
	fullIPRaw := strings.TrimSpace(strings.ToLower(os.Getenv("PIULINK_PUNCH_LOG_FULL_IP")))
	return &punchAuditLogger{
		path:     strings.TrimSpace(os.Getenv("PIULINK_PUNCH_LOG_PATH")),
		fullIP:   fullIPRaw == "1" || fullIPRaw == "true",
		maxBytes: defaultPunchLogMaxBytes,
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

func (l *punchAuditLogger) emit(rec punchAuditRecord) {
	if l == nil {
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
	if stdLog != nil {
		stdLog(line)
	} else {
		log.Printf("punch_audit %s", line)
	}
	if path != "" {
		if err := appendJSONLWithRotation(path, append(encoded, '\n'), maxBytes); err != nil {
			log.Printf("punch_audit file write error (%s): %v", path, err)
		}
	}
	l.mu.Unlock()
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
	d.hostOfferDelivered = true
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
				stats.V2HostV4++
			} else {
				stats.V2HostV6++
			}
			stats.Total++
		case "srflx":
			if ip.Is4() {
				stats.V2SrflxV4++
			} else {
				stats.V2SrflxV6++
			}
			stats.Total++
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
			stats.Total++
		case "upnp_v4":
			stats.UpnpV4++
			stats.Total++
		case "srflx_v4":
			stats.SrflxV4++
			stats.Total++
		case "host_v6":
			stats.HostV6++
			stats.Total++
		case "srflx_v6":
			stats.SrflxV6++
			stats.Total++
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
	p.signalCount++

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
				if body.Stage != nil {
					stage := *body.Stage
					if d.stageSeen == nil {
						d.stageSeen = map[int]bool{}
					}
					if !d.stageSeen[stage] {
						d.stageSeen[stage] = true
						d.stages = append(d.stages, stage)
					}
				}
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
	case "punch_win":
		d.punchWinSeen = true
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

func (c *call) buildPeerSummary(role int, fullIP bool) punchPeerSummary {
	d := c.diag
	p := &d.peers[role]
	proto := ""
	switch {
	case p.v3Seen && p.v2Seen:
		proto = "both"
	case p.v3Seen:
		proto = "v3"
	case p.v2Seen:
		proto = "v2"
	}
	var privNets []string
	if len(p.privateNets) > 0 {
		privNets = make([]string, 0, len(p.privateNets))
		for k := range p.privateNets {
			privNets = append(privNets, k)
		}
		sort.Strings(privNets)
	}
	return punchPeerSummary{
		PeerIP:      formatPeerIP(p.rawPeerIP, fullIP),
		Joined:      p.v3Seen || p.v2Seen,
		Protocol:    proto,
		SignalCount: p.signalCount,
		SignalRttMs: p.signalRttMs,
		Nat:         p.nat,
		Candidates:  p.candidates,
		PrivateNets: privNets,
		Report:      p.report,
	}
}

func (c *call) buildAuditRecord(now time.Time, flushReason string, fullIP bool) punchAuditRecord {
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

	rec := punchAuditRecord{
		Timestamp:          now.UTC().Format(time.RFC3339Nano),
		CallID:             c.offer.ID,
		Protocol:           protocol,
		FlushReason:        flushReason,
		DurationMs:         durationMs,
		HostOfferDelivered: d.hostOfferDelivered,
		PunchWinSeen:       d.punchWinSeen,
		Stages:             append([]int(nil), d.stages...),
		Modes:              append([]string(nil), d.modes...),
		Client:             client,
		Host:               host,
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
		if primary == nil || (!isSuccessOutcome(primary.Outcome) && secondary != nil && isSuccessOutcome(secondary.Outcome)) {
			primary, secondary = secondary, primary
		}
		if primary != nil {
			rec.Outcome = primary.Outcome
			rec.WinPath = primary.WinPath
			rec.FailReason = primary.FailReason
			rec.FailDetail = primary.FailDetail
			rec.FinalStage = primary.Stage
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
			if rec.FailReason == "" {
				rec.FailReason = secondary.FailReason
			}
			if rec.FailDetail == "" {
				rec.FailDetail = secondary.FailDetail
			}
			if rec.FinalStage == nil {
				rec.FinalStage = secondary.Stage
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
