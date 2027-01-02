package main

import (
	"bytes"
	"crypto/rand"
	"crypto/subtle"
	"crypto/x509"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"io"
	"log"
	"net/http"
	"regexp"
	"strconv"
	"strings"
	"sync"
	"time"
)

type offer struct {
	ID        string `json:"id"`
	Time      int64  `json:"time"`
	Cert      string `json:"cert"`
	Wrapped   string `json:"wrapped"`
	Signature string `json:"signature"`
}
type iceInfo struct {
	User        string   `json:"user"`
	Password    string   `json:"password"`
	Candidates  []string `json:"candidates"`
	Fingerprint string   `json:"fingerprint"`
	Proof       string   `json:"proof"`
}
type signalEvent struct {
	Seq        uint32          `json:"seq"`
	ServerTime int64           `json:"serverTimeMs"`
	Payload    json.RawMessage `json:"payload"`
}

const maxV3Events = 32
const maxV3PayloadBytes = 4096
const maxHostLongPollWait = 25 * time.Second
const hostPollBaseTTL = 60 * time.Second
const v3SignalWindow = 5 * time.Second
const v3SignalMaxPerWindow = 48
const maxCallsPerPeerIP = 16

type call struct {
	room        string
	offer       offer
	expires     time.Time
	tickets     [2]string
	openPeer    string
	ice         [2]*iceInfo
	lastOffered time.Time
	v3Seen      [2]bool
	v3Events    [2][]signalEvent
	v3RateStart [2]time.Time
	v3RateCount [2]int
	v3Wake      [2]chan struct{}
	diag        *punchCallDiag
}
type punchState struct {
	sync.Mutex
	calls           map[string]*call
	hosts           map[string]hostPoll
	hostWake        map[string]chan struct{}
	logger          *punchAuditLogger
	openLimiter     *ipRateLimiter
	identityLimiter *ipRateLimiter
}

func (s *punchState) openRateLimiter() *ipRateLimiter {
	s.Lock()
	defer s.Unlock()
	if s.openLimiter == nil {
		s.openLimiter = newIPRateLimiter(20, time.Minute, 4096)
	}
	return s.openLimiter
}

func (s *punchState) identityRateLimiter() *ipRateLimiter {
	s.Lock()
	defer s.Unlock()
	if s.identityLimiter == nil {
		s.identityLimiter = newIPRateLimiter(60, time.Minute, 4096)
	}
	return s.identityLimiter
}
type hostPoll struct {
	cert         string
	until        time.Time
	publicDirect string
	busy         bool
	seq          uint64
	peer         string
}

var punches = punchState{
	calls:    map[string]*call{},
	hosts:    map[string]hostPoll{},
	hostWake: map[string]chan struct{}{},
}

func parsePreferWait(header string) time.Duration {
	if header == "" {
		return 0
	}
	for _, part := range strings.FieldsFunc(header, func(r rune) bool {
		return r == ',' || r == ';'
	}) {
		kv := strings.TrimSpace(part)
		if !strings.HasPrefix(strings.ToLower(kv), "wait=") {
			continue
		}
		secs, err := strconv.Atoi(strings.TrimSpace(kv[5:]))
		if err != nil || secs <= 0 {
			return 0
		}
		wait := time.Duration(secs) * time.Second
		if wait > maxHostLongPollWait {
			return maxHostLongPollWait
		}
		return wait
	}
	return 0
}

func (s *punchState) hostWakeChanLocked(room string) chan struct{} {
	if s.hostWake == nil {
		s.hostWake = map[string]chan struct{}{}
	}
	ch := s.hostWake[room]
	if ch == nil {
		ch = make(chan struct{})
		s.hostWake[room] = ch
	}
	return ch
}

func (s *punchState) wakeHostLocked(room string) {
	if ch := s.hostWake[room]; ch != nil {
		close(ch)
		delete(s.hostWake, room)
	}
}

func (s *punchState) nextOfferLocked(room string, now time.Time) *call {
	var next *call
	for _, c := range s.calls {
		if c.room != room || c.ice[1] != nil || c.v3Seen[1] || now.Sub(c.lastOffered) < 1500*time.Millisecond {
			continue
		}
		if next == nil || c.lastOffered.Before(next.lastOffered) {
			next = c
		}
	}
	return next
}
var sidPattern = regexp.MustCompile("^[a-f0-9]{32}$")
var candidatePattern = regexp.MustCompile(`^[[:alnum:]+/]{1,32} 1 (?i:udp) [0-9]+ [0-9a-fA-F:.]+ [0-9]+ typ (host|srflx)( raddr [0-9a-fA-F:.]+ rport [0-9]+)?( ufrag [[:alnum:]+/_-]{1,128})?( generation [0-9]+)?( network-id [0-9]+)?( network-cost [0-9]+)?$`)

func newTicket() (string, error) {
	var b [32]byte
	if _, err := rand.Read(b[:]); err != nil {
		return "", err
	}
	return hex.EncodeToString(b[:]), nil
}

func isEssentialSignalEvent(payload json.RawMessage) bool {
	var meta struct {
		Type   string `json:"type"`
		Kind   string `json:"kind"`
		Action string `json:"action"`
		SDP    string `json:"sdp"`
	}
	if json.Unmarshal(payload, &meta) != nil {
		return false
	}
	if meta.SDP != "" {
		return true
	}
	for _, field := range []string{meta.Type, meta.Kind, meta.Action} {
		switch strings.ToLower(strings.TrimSpace(field)) {
		case "offer", "answer", "ice-info", "iceinfo", "init", "fingerprint", "ready", "hello", "stage_sync", "punch_win":
			return true
		}
	}
	return false
}

func isCandidatesSignalEvent(payload json.RawMessage) bool {
	var meta struct {
		Type   string `json:"type"`
		Kind   string `json:"kind"`
		Action string `json:"action"`
	}
	if json.Unmarshal(payload, &meta) != nil {
		return false
	}
	for _, field := range []string{meta.Type, meta.Kind, meta.Action} {
		if strings.ToLower(strings.TrimSpace(field)) == "candidates" {
			return true
		}
	}
	return false
}
func decodeSmall(w http.ResponseWriter, r *http.Request, v any) bool {
	d := json.NewDecoder(http.MaxBytesReader(w, r.Body, 8192))
	d.DisallowUnknownFields()
	if d.Decode(v) != nil || d.Decode(new(any)) != io.EOF {
		w.WriteHeader(400)
		return false
	}
	return true
}
func validCert(s string) bool {
	b, err := base64.StdEncoding.DecodeString(s)
	if err != nil || len(b) > 3072 {
		return false
	}
	_, err = x509.ParseCertificate(b)
	return err == nil
}
func sendJSON(w http.ResponseWriter, v any) {
	w.Header().Set("Content-Type", "application/json")
	if err := json.NewEncoder(w).Encode(v); err != nil {
		log.Printf("sendJSON encode failed: %v", err)
	}
}
func sendStatusJSON(w http.ResponseWriter, status int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	if err := json.NewEncoder(w).Encode(v); err != nil {
		log.Printf("sendStatusJSON encode failed: %v", err)
	}
}
func (d *directory) online(room string) bool {
	d.Lock()
	defer d.Unlock()
	e, ok := d.rooms[room]
	return ok && d.now().Before(e.until)
}
func (s *punchState) pruneLocked(now time.Time) []punchAuditRecord {
	fullIP := s.auditLogger().useFullIP()
	var flushed []punchAuditRecord
	for id, c := range s.calls {
		if !now.Before(c.expires) {
			if c.diag == nil || !c.diag.flushed {
				d := c.ensureDiag(now)
				d.flushed = true
				rec := c.buildAuditRecord(now, "expired", fullIP)
				if rec.CallID == "" {
					rec.CallID = id
				}
				flushed = append(flushed, rec)
			}
			delete(s.calls, id)
			continue
		}
		if c.diag != nil && !c.diag.flushed && !c.diag.flushAfter.IsZero() && !now.Before(c.diag.flushAfter) {
			c.diag.flushed = true
			rec := c.buildAuditRecord(now, "report_grace", fullIP)
			if rec.CallID == "" {
				rec.CallID = id
			}
			flushed = append(flushed, rec)
		}
	}
	for id, h := range s.hosts {
		if !now.Before(h.until) {
			delete(s.hosts, id)
		}
	}
	if len(s.hostWake) > 0 {
		var activeRooms map[string]struct{}
		for room := range s.hostWake {
			if _, ok := s.hosts[room]; ok {
				continue
			}
			if activeRooms == nil {
				activeRooms = make(map[string]struct{}, len(s.calls))
				for _, c := range s.calls {
					activeRooms[c.room] = struct{}{}
				}
			}
			if _, hasCall := activeRooms[room]; !hasCall {
				delete(s.hostWake, room)
			}
		}
	}
	return flushed
}

func (s *punchState) revokeRoom(room string, now time.Time) {
	s.Lock()
	delete(s.hosts, room)
	s.wakeHostLocked(room)
	var flushed []punchAuditRecord
	fullIP := s.auditLogger().useFullIP()
	for id, c := range s.calls {
		if c.room != room {
			continue
		}
		s.wakeV3Locked(c, 0)
		s.wakeV3Locked(c, 1)
		if c.diag != nil && !c.diag.flushed {
			c.diag.flushed = true
			rec := c.buildAuditRecord(now, "revoked", fullIP)
			if rec.CallID == "" {
				rec.CallID = id
			}
			flushed = append(flushed, rec)
		}
		delete(s.calls, id)
	}
	s.Unlock()
	s.emitAudits(flushed)
}

func (s *punchState) PruneExpired(now time.Time) {
	s.Lock()
	flushed := s.pruneLocked(now)
	openLim := s.openLimiter
	idLim := s.identityLimiter
	s.Unlock()
	if openLim != nil {
		openLim.prune(now)
	}
	if idLim != nil {
		idLim.prune(now)
	}
	s.emitAudits(flushed)
	s.auditLogger().maybeFlushStats(now)
}
func (s *punchState) serve(w http.ResponseWriter, r *http.Request, key string, d *directory) {
	now := d.now()
	switch r.URL.Path {
	case prefix + "v2/host":
		var req struct {
			HostID string `json:"hostId"`
			Cert   string `json:"cert"`
		}
		if !decodeSmall(w, r, &req) {
			return
		}
		room := roomKey(key, req.HostID)
		if !d.online(room) {
			w.WriteHeader(404)
			return
		}
		if !validCert(req.Cert) {
			w.WriteHeader(400)
			return
		}
		status := r.Header.Get("X-PiuLink-Public-Direct")
		if status != "enabled" && status != "disabled" {
			status = ""
		}
		busy := r.Header.Get("X-PiuLink-Host-Busy") == "1"
		wait := parsePreferWait(r.Header.Get("Prefer"))
		pollTTL := hostPollBaseTTL
		if minTTL := wait + 35*time.Second; minTTL > pollTTL {
			pollTTL = minTTL
		}
		peerHeader := resolvePeerIP(r)
		s.Lock()
		flushed := s.pruneLocked(now)
		pollSeq := s.hosts[room].seq + 1
		s.hosts[room] = hostPoll{cert: req.Cert, until: now.Add(pollTTL), publicDirect: status, busy: busy, seq: pollSeq}
		if busy {
			s.Unlock()
			s.emitAudits(flushed)
			w.WriteHeader(http.StatusNoContent)
			return
		}
		// Receiving the Host's authenticated ICE description or v3 signal acknowledges the offer.
		// A lost poll reply must not consume it. New offers take precedence over retries.
		if next := s.nextOfferLocked(room, now); next != nil {
			next.lastOffered = now
			next.recordHostOfferDelivered(peerHeader, now)
			reply := map[string]any{"offer": next.offer, "ticket": next.tickets[1]}
			s.Unlock()
			s.emitAudits(flushed)
			sendJSON(w, reply)
			return
		}
		if wait <= 0 {
			s.Unlock()
			s.emitAudits(flushed)
			w.WriteHeader(http.StatusNoContent)
			return
		}
		ch := s.hostWakeChanLocked(room)
		s.Unlock()
		s.emitAudits(flushed)

		w.Header().Set("Preference-Applied", "wait="+strconv.Itoa(int(wait/time.Second)))
		timer := time.NewTimer(wait)
		defer timer.Stop()
		select {
		case <-ch:
		case <-timer.C:
		case <-r.Context().Done():
			return
		}

		nowAfter := d.now()
		s.Lock()
		flushedAfter := s.pruneLocked(nowAfter)
		// Only the current registration may refresh its TTL or consume an offer.
		if cur, exists := s.hosts[room]; exists && cur.seq == pollSeq && d.online(room) {
			cur.until = nowAfter.Add(hostPollBaseTTL)
			s.hosts[room] = cur
			if next := s.nextOfferLocked(room, nowAfter); next != nil {
				next.lastOffered = nowAfter
				next.recordHostOfferDelivered(peerHeader, nowAfter)
				reply := map[string]any{"offer": next.offer, "ticket": next.tickets[1]}
				s.Unlock()
				s.emitAudits(flushedAfter)
				sendJSON(w, reply)
				return
			}
		}
		s.Unlock()
		s.emitAudits(flushedAfter)
		w.WriteHeader(http.StatusNoContent)
	case prefix + "v2/identity":
		if peer := resolvePeerIP(r); peer != "" {
			if ok, retry := s.identityRateLimiter().allow(peer, now); !ok {
				secs := int(retry.Seconds()) + 1
				if secs < 1 {
					secs = 1
				}
				w.Header().Set("Retry-After", strconv.Itoa(secs))
				w.WriteHeader(http.StatusTooManyRequests)
				return
			}
		}
		s.Lock()
		h := s.hosts[key]
		s.Unlock()
		if !now.Before(h.until) || !d.online(key) {
			w.WriteHeader(404)
			return
		}
		reply := map[string]string{"cert": h.cert}
		if h.publicDirect != "" {
			reply["publicDirect"] = h.publicDirect
		}
		sendJSON(w, reply)
	case prefix + "v2/open":
		peerIP := resolvePeerIP(r)
		if peerIP != "" {
			if ok, retry := s.openRateLimiter().allow(peerIP, now); !ok {
				secs := int(retry.Seconds()) + 1
				if secs < 1 {
					secs = 1
				}
				w.Header().Set("Retry-After", strconv.Itoa(secs))
				w.WriteHeader(http.StatusTooManyRequests)
				return
			}
		}
		if !d.online(key) {
			w.WriteHeader(404)
			return
		}
		var o offer
		if !decodeSmall(w, r, &o) {
			return
		}
		if !sidPattern.MatchString(o.ID) {
			sendStatusJSON(w, http.StatusBadRequest, map[string]any{"error": "invalid_session_id"})
			return
		}
		if o.Time < now.Unix()-45 {
			sendStatusJSON(w, http.StatusBadRequest, map[string]any{
				"error":      "clock_skew",
				"direction":  "behind",
				"serverTime": now.Unix(),
				"skewSecs":   o.Time - now.Unix(),
			})
			return
		}
		if o.Time > now.Unix()+45 {
			sendStatusJSON(w, http.StatusBadRequest, map[string]any{
				"error":      "clock_skew",
				"direction":  "ahead",
				"serverTime": now.Unix(),
				"skewSecs":   o.Time - now.Unix(),
			})
			return
		}
		if len(o.Wrapped) > 768 {
			sendStatusJSON(w, http.StatusBadRequest, map[string]any{"error": "wrapped_too_large"})
			return
		}
		if len(o.Signature) > 768 {
			sendStatusJSON(w, http.StatusBadRequest, map[string]any{"error": "signature_too_large"})
			return
		}
		if !validCert(o.Cert) {
			sendStatusJSON(w, http.StatusBadRequest, map[string]any{"error": "invalid_cert"})
			return
		}
		var flushed []punchAuditRecord
		defer func() { s.emitAudits(flushed) }()
		s.Lock()
		defer s.Unlock()
		flushed = s.pruneLocked(now)
		host, ok := s.hosts[key]
		if !ok {
			w.WriteHeader(404)
			return
		}
		if host.publicDirect == "disabled" {
			w.WriteHeader(http.StatusForbidden)
			return
		}
		if existing := s.calls[o.ID]; existing != nil {
			// The opening reply can be lost after allocation. Only an identical
			// signed request in the same room may recover its source ticket.
			if existing.room == key && existing.offer == o {
				sendJSON(w, map[string]string{"ticket": existing.tickets[0]})
				return
			}
			w.WriteHeader(409)
			return
		}
		if host.busy {
			w.Header().Set("Retry-After", "2")
			w.WriteHeader(http.StatusTooManyRequests)
			return
		}
		n := 0
		peerCalls := 0
		for _, c := range s.calls {
			if c.room == key {
				n++
			}
			if peerIP != "" && c.openPeer == peerIP {
				peerCalls++
			}
		}
		if n >= 16 || (peerIP != "" && peerCalls >= maxCallsPerPeerIP) || len(s.calls) >= 512 {
			w.Header().Set("Retry-After", "2")
			w.WriteHeader(http.StatusTooManyRequests)
			return
		}
		t0, err := newTicket()
		if err != nil {
			w.WriteHeader(http.StatusInternalServerError)
			return
		}
		t1, err := newTicket()
		if err != nil {
			w.WriteHeader(http.StatusInternalServerError)
			return
		}
		c := &call{room: key, offer: o, expires: now.Add(65 * time.Second), tickets: [2]string{t0, t1}, openPeer: peerIP, diag: newPunchCallDiag(now)}
		c.recordPeerIP(0, peerIP, now)
		s.calls[o.ID] = c
		defaultUsageStats.RecordPunchOpen(key, peerIP, now)
		s.wakeHostLocked(key)
		sendJSON(w, map[string]string{"ticket": c.tickets[0]})
	case prefix + "v2/exchange":
		var req struct {
			ID   string  `json:"id"`
			Info iceInfo `json:"info"`
		}
		if !decodeSmall(w, r, &req) {
			return
		}
		s.Lock()
		defer s.Unlock()
		c := s.calls[req.ID]
		if c == nil || !now.Before(c.expires) {
			w.WriteHeader(404)
			return
		}
		role := 0
		if subtle.ConstantTimeCompare([]byte(key), []byte(c.tickets[1])) == 1 {
			role = 1
		} else if subtle.ConstantTimeCompare([]byte(key), []byte(c.tickets[0])) != 1 {
			w.WriteHeader(403)
			return
		}
		info := req.Info
		if len(info.Candidates) < 1 || len(info.Candidates) > 24 || len(info.User) > 128 || len(info.Password) > 128 || len(info.Proof) != 43 || (role == 1 && !credential.MatchString(info.Fingerprint)) || (role == 0 && info.Fingerprint != "") {
			w.WriteHeader(400)
			return
		}
		for _, cand := range info.Candidates {
			if len(cand) > 240 || !candidatePattern.MatchString(cand) {
				w.WriteHeader(400)
				return
			}
		}
		first := c.ice[role] == nil
		if first {
			c.ice[role] = &info
			s.wakeV3Locked(c, 1-role)
		}
		c.recordV2Exchange(role, resolvePeerIP(r), &info, first, now)
		if peer := c.ice[1-role]; peer != nil {
			sendJSON(w, peer)
		} else {
			w.WriteHeader(204)
		}
	default:
		http.NotFound(w, r)
	}
}

func (s *punchState) wakeV3Locked(c *call, role int) {
	if ch := c.v3Wake[role]; ch != nil {
		close(ch)
		c.v3Wake[role] = nil
	}
}

func (c *call) peerMode(role int) string {
	peer := 1 - role
	if c.ice[peer] != nil {
		return "v2"
	}
	if c.v3Seen[peer] {
		return "v3"
	}
	return "unknown"
}

func (s *punchState) serveV3(w http.ResponseWriter, r *http.Request, key string, d *directory) {
	now := d.now()
	switch r.URL.Path {
	case prefix + "v3/signal":
		var req struct {
			ID      string          `json:"id"`
			Payload json.RawMessage `json:"payload"`
		}
		if !decodeSmall(w, r, &req) {
			return
		}
		trimmed := bytes.TrimSpace(req.Payload)
		if !sidPattern.MatchString(req.ID) || len(trimmed) < 2 || len(trimmed) > maxV3PayloadBytes || trimmed[0] != '{' || !json.Valid(trimmed) {
			w.WriteHeader(400)
			return
		}
		var toFlush *punchAuditRecord
		defer func() {
			if toFlush != nil {
				s.emitAudit(*toFlush)
			}
		}()
		s.Lock()
		defer s.Unlock()
		c := s.calls[req.ID]
		if c == nil || !now.Before(c.expires) {
			w.WriteHeader(404)
			return
		}
		role := 0
		if subtle.ConstantTimeCompare([]byte(key), []byte(c.tickets[1])) == 1 {
			role = 1
		} else if subtle.ConstantTimeCompare([]byte(key), []byte(c.tickets[0])) != 1 {
			w.WriteHeader(403)
			return
		}
		if c.v3RateStart[role].IsZero() || !now.Before(c.v3RateStart[role].Add(v3SignalWindow)) {
			c.v3RateStart[role] = now
			c.v3RateCount[role] = 0
		}
		if c.v3RateCount[role] >= v3SignalMaxPerWindow {
			w.Header().Set("Retry-After", "1")
			w.WriteHeader(http.StatusTooManyRequests)
			return
		}
		c.v3RateCount[role]++

		var seq uint32 = 1
		if n := len(c.v3Events[role]); n > 0 {
			seq = c.v3Events[role][n-1].Seq + 1
		}
		ev := signalEvent{
			Seq:        seq,
			ServerTime: now.UnixMilli(),
			Payload:    append(json.RawMessage(nil), trimmed...),
		}
		if len(c.v3Events[role]) >= maxV3Events {
			evictIdx := -1
			candFallbackIdx := -1
			for i, existing := range c.v3Events[role] {
				if !isEssentialSignalEvent(existing.Payload) {
					if isCandidatesSignalEvent(existing.Payload) {
						if candFallbackIdx < 0 {
							candFallbackIdx = i
						}
					} else {
						evictIdx = i
						break
					}
				}
			}
			if evictIdx < 0 {
				evictIdx = candFallbackIdx
			}
			if evictIdx < 0 {
				w.Header().Set("Retry-After", "1")
				w.WriteHeader(http.StatusTooManyRequests)
				return
			}
			c.v3Events[role] = append(c.v3Events[role][:evictIdx], c.v3Events[role][evictIdx+1:]...)
		}
		c.v3Events[role] = append(c.v3Events[role], ev)
		c.v3Seen[role] = true
		toFlush = c.recordV3Signal(role, resolvePeerIP(r), trimmed, now, s.auditLogger().useFullIP())
		if toFlush != nil && toFlush.CallID == "" {
			toFlush.CallID = req.ID
		}
		s.wakeV3Locked(c, 1-role)
		extra := extraStunServers
		if extra == nil {
			extra = []string{}
		}
		sendJSON(w, map[string]any{
			"ackSeq":       seq,
			"serverTimeMs": now.UnixMilli(),
			"peerMode":     c.peerMode(role),
			"extraStun":    extra,
		})
	case prefix + "v3/poll":
		var req struct {
			ID       string `json:"id"`
			AfterSeq uint32 `json:"afterSeq"`
			WaitMs   int    `json:"waitMs"`
		}
		if !decodeSmall(w, r, &req) || !sidPattern.MatchString(req.ID) {
			w.WriteHeader(400)
			return
		}
		waitMs := req.WaitMs
		if waitMs < 0 {
			waitMs = 0
		} else if waitMs > 4000 {
			waitMs = 4000
		}
		collect := func(c *call, role int, current time.Time) map[string]any {
			peer := 1 - role
			events := []signalEvent{}
			// Leave room for the outer JSON object within the client's 32 KiB response limit.
			const eventBudget = 30 * 1024
			size := 0
			for _, ev := range c.v3Events[peer] {
				if ev.Seq <= req.AfterSeq {
					continue
				}
				encoded, err := json.Marshal(ev)
				if err != nil || size+len(encoded)+1 > eventBudget {
					break
				}
				events = append(events, ev)
				size += len(encoded) + 1
			}
			return map[string]any{
				"serverTimeMs": current.UnixMilli(),
				"peerMode":     c.peerMode(role),
				"events":       events,
			}
		}

		s.Lock()
		c := s.calls[req.ID]
		if c == nil || !now.Before(c.expires) {
			s.Unlock()
			w.WriteHeader(404)
			return
		}
		role := 0
		if subtle.ConstantTimeCompare([]byte(key), []byte(c.tickets[1])) == 1 {
			role = 1
		} else if subtle.ConstantTimeCompare([]byte(key), []byte(c.tickets[0])) != 1 {
			s.Unlock()
			w.WriteHeader(403)
			return
		}
		c.recordPeerIP(role, resolvePeerIP(r), now)
		resp := collect(c, role, now)
		events := resp["events"].([]signalEvent)
		if len(events) > 0 || resp["peerMode"] == "v2" || waitMs == 0 {
			s.Unlock()
			sendJSON(w, resp)
			return
		}
		ch := c.v3Wake[role]
		if ch == nil {
			ch = make(chan struct{})
			c.v3Wake[role] = ch
		}
		s.Unlock()

		timer := time.NewTimer(time.Duration(waitMs) * time.Millisecond)
		select {
		case <-ch:
		case <-timer.C:
		case <-r.Context().Done():
		}
		timer.Stop()

		now = d.now()
		s.Lock()
		c = s.calls[req.ID]
		if c == nil || !now.Before(c.expires) {
			s.Unlock()
			w.WriteHeader(404)
			return
		}
		resp = collect(c, role, now)
		s.Unlock()
		sendJSON(w, resp)
	default:
		http.NotFound(w, r)
	}
}
