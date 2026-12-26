package main

import (
	"crypto/rand"
	"crypto/sha256"
	"encoding/binary"
	"encoding/json"
	"errors"
	"log"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"time"
)

const (
	defaultUsageRetentionDays = 365
	defaultUsageFlushInterval = 5 * time.Minute
	defaultUsageMaxSetEntries = 100000
)

type usageDailyRecord struct {
	Day                  string `json:"day"`
	UpdatedAt            string `json:"updatedAt"`
	Node                 string `json:"node,omitempty"`
	ActiveHosts          int    `json:"activeHosts"`
	PeakOnlineHosts      int    `json:"peakOnlineHosts"`
	ActiveResolveRooms   int    `json:"activeResolveRooms"`
	ActivePunchRooms     int    `json:"activePunchRooms"`
	ActiveClientPrefixes int    `json:"activeClientPrefixes"`
	PunchTotal           int    `json:"punchTotal"`
	PunchOK              int    `json:"punchOk"`
	PunchFailed          int    `json:"punchFailed"`
	PunchCancelled       int    `json:"punchCancelled"`
	PunchExpired         int    `json:"punchExpired"`
	PunchOther           int    `json:"punchOther"`
	Capped               bool   `json:"capped,omitempty"`
	Restarts             int    `json:"restarts,omitempty"`
}

type usageStatsTracker struct {
	mu            sync.Mutex
	path          string
	node          string
	retentionDays int
	flushInterval time.Duration
	maxSetEntries int
	now           func() time.Time
	loadRecords   func(string) (map[string]usageDailyRecord, error)

	day                string
	seedDay            string
	salt               [32]byte
	lastFlush          time.Time
	dirty              bool
	hasActivity        bool
	capped             bool
	restarts           int
	baseActiveHosts    int
	baseResolveRooms   int
	basePunchRooms     int
	baseClientPrefixes int
	hostSet            map[uint64]struct{}
	resolveRooms       map[uint64]struct{}
	punchRooms         map[uint64]struct{}
	clientPrefix       map[uint64]struct{}
	peakOnline         int
	punchTotal         int
	punchOK            int
	punchFailed        int
	punchCancel        int
	punchExpired       int
	punchOther         int
	seededToday        bool
}

var defaultUsageStats = newUsageStatsTrackerFromEnv()

func newUsageStatsTrackerFromEnv() *usageStatsTracker {
	usagePath := strings.TrimSpace(os.Getenv("PIULINK_USAGE_STATS_PATH"))
	if usagePath == "" {
		if auditPath := strings.TrimSpace(os.Getenv("PIULINK_PUNCH_LOG_PATH")); auditPath != "" {
			usagePath = deriveUsageStatsPath(auditPath)
		}
	}
	node := strings.TrimSpace(os.Getenv("PIULINK_NODE_NAME"))
	if node == "" {
		if host, err := os.Hostname(); err == nil {
			node = strings.TrimSpace(host)
		}
	}
	return newUsageStatsTracker(usagePath, node)
}

func deriveUsageStatsPath(auditPath string) string {
	dir, _, ext := splitLogBase(auditPath)
	if ext == "" {
		ext = ".jsonl"
	}
	name := "usage-daily" + ext
	if dir == "" || dir == "." {
		return name
	}
	return filepath.Join(dir, name)
}

func newUsageStatsTracker(path, node string) *usageStatsTracker {
	t := &usageStatsTracker{
		path:          path,
		node:          node,
		retentionDays: defaultUsageRetentionDays,
		flushInterval: defaultUsageFlushInterval,
		maxSetEntries: defaultUsageMaxSetEntries,
		now:           time.Now,
		hostSet:       make(map[uint64]struct{}),
		resolveRooms:  make(map[uint64]struct{}),
		punchRooms:    make(map[uint64]struct{}),
		clientPrefix:  make(map[uint64]struct{}),
	}
	t.rotateLocked(t.now().UTC(), false)
	t.seedDay = t.day
	t.seedRestartCountLocked()
	return t
}

func (t *usageStatsTracker) loadRecordsLocked() (map[string]usageDailyRecord, error) {
	if t.loadRecords != nil {
		return t.loadRecords(t.path)
	}
	return loadUsageDailyRecords(t.path)
}

func (t *usageStatsTracker) applyRestartSeedLocked(prev usageDailyRecord) {
	t.restarts = prev.Restarts + 1
	// Keep today's peak, cumulative punch counts, capped flag, and persisted UV
	// lower bounds so a same-day restart does not overwrite or zero them.
	// UV hash sets intentionally stay empty because raw IDs are never persisted.
	if prev.ActiveHosts > t.baseActiveHosts {
		t.baseActiveHosts = prev.ActiveHosts
	}
	if prev.ActiveResolveRooms > t.baseResolveRooms {
		t.baseResolveRooms = prev.ActiveResolveRooms
	}
	if prev.ActivePunchRooms > t.basePunchRooms {
		t.basePunchRooms = prev.ActivePunchRooms
	}
	if prev.ActiveClientPrefixes > t.baseClientPrefixes {
		t.baseClientPrefixes = prev.ActiveClientPrefixes
	}
	if prev.Capped {
		t.capped = true
	}
	if prev.PeakOnlineHosts > t.peakOnline {
		t.peakOnline = prev.PeakOnlineHosts
	}
	t.punchTotal += prev.PunchTotal
	t.punchOK += prev.PunchOK
	t.punchFailed += prev.PunchFailed
	t.punchCancel += prev.PunchCancelled
	t.punchExpired += prev.PunchExpired
	t.punchOther += prev.PunchOther
	t.hasActivity = true
}

func (t *usageStatsTracker) seedRestartCountLocked() {
	if t.path == "" || t.seededToday {
		return
	}
	records, err := t.loadRecordsLocked()
	if err != nil {
		if errors.Is(err, os.ErrNotExist) {
			t.seededToday = true
		} else {
			log.Printf("usage_stats seed read error (%s): %v", t.path, err)
		}
		return
	}
	t.seededToday = true
	if prev, ok := records[t.day]; ok {
		t.applyRestartSeedLocked(prev)
		t.dirty = true
	}
}

func (t *usageStatsTracker) rotateLocked(now time.Time, flushPrev bool) {
	day := now.UTC().Format("2006-01-02")
	if t.day == day {
		return
	}
	// Once the current day has recorded activity (or rolled forward), ignore
	// out-of-order timestamps from an earlier UTC day so we never flush/reset
	// the newer day or overwrite the older day without its baseline.
	if t.day != "" && day < t.day && t.hasActivity {
		return
	}
	if flushPrev && t.day != "" && t.dirty {
		t.flushLocked(now.UTC())
	}
	t.day = day
	if _, err := rand.Read(t.salt[:]); err != nil {
		binary.LittleEndian.PutUint64(t.salt[:8], uint64(now.UnixNano()))
	}
	t.hostSet = make(map[uint64]struct{})
	t.resolveRooms = make(map[uint64]struct{})
	t.punchRooms = make(map[uint64]struct{})
	t.clientPrefix = make(map[uint64]struct{})
	t.baseActiveHosts = 0
	t.baseResolveRooms = 0
	t.basePunchRooms = 0
	t.baseClientPrefixes = 0
	t.peakOnline = 0
	t.punchTotal = 0
	t.punchOK = 0
	t.punchFailed = 0
	t.punchCancel = 0
	t.punchExpired = 0
	t.punchOther = 0
	t.capped = false
	t.restarts = 0
	t.dirty = false
	t.lastFlush = now.UTC()
	if flushPrev {
		t.hasActivity = true
	}
}

func (t *usageStatsTracker) hashKeyLocked(kind, value string) uint64 {
	h := sha256.New()
	h.Write(t.salt[:])
	h.Write([]byte(kind))
	h.Write([]byte{0})
	h.Write([]byte(value))
	sum := h.Sum(nil)
	return binary.LittleEndian.Uint64(sum[:8])
}

func (t *usageStatsTracker) addUniqueLocked(set map[uint64]struct{}, kind, value string) {
	if value == "" {
		return
	}
	k := t.hashKeyLocked(kind, value)
	if _, exists := set[k]; exists {
		return
	}
	limit := t.maxSetEntries
	if limit <= 0 {
		limit = defaultUsageMaxSetEntries
	}
	if len(set) >= limit {
		if !t.capped {
			t.capped = true
			t.dirty = true
		}
		return
	}
	set[k] = struct{}{}
	t.dirty = true
}

func maskUsagePrefix(rawPeerIP string) string {
	ip, ok := parsePeerAddr(rawPeerIP)
	if !ok {
		return ""
	}
	return formatPeerIP(ip, false)
}

func (t *usageStatsTracker) RecordPublish(roomKey string, onlineHosts int, now time.Time) {
	if t == nil {
		return
	}
	now = now.UTC()
	t.mu.Lock()
	defer t.mu.Unlock()
	t.rotateLocked(now, true)
	t.hasActivity = true
	t.addUniqueLocked(t.hostSet, "host", roomKey)
	if onlineHosts > t.peakOnline {
		t.peakOnline = onlineHosts
		t.dirty = true
	}
}

func (t *usageStatsTracker) RecordOnlineHosts(onlineHosts int, now time.Time) {
	if t == nil {
		return
	}
	now = now.UTC()
	t.mu.Lock()
	defer t.mu.Unlock()
	t.rotateLocked(now, true)
	t.hasActivity = true
	if onlineHosts > t.peakOnline {
		t.peakOnline = onlineHosts
		t.dirty = true
	}
}

func (t *usageStatsTracker) RecordResolve(room, peerIP string, now time.Time) {
	if t == nil {
		return
	}
	now = now.UTC()
	t.mu.Lock()
	defer t.mu.Unlock()
	t.rotateLocked(now, true)
	t.hasActivity = true
	t.addUniqueLocked(t.resolveRooms, "resolve", room)
	if pfx := maskUsagePrefix(peerIP); pfx != "" {
		t.addUniqueLocked(t.clientPrefix, "client", pfx)
	}
}

func (t *usageStatsTracker) RecordPunchOpen(room, peerIP string, now time.Time) {
	if t == nil {
		return
	}
	now = now.UTC()
	t.mu.Lock()
	defer t.mu.Unlock()
	t.rotateLocked(now, true)
	t.hasActivity = true
	t.addUniqueLocked(t.punchRooms, "punch", room)
	if pfx := maskUsagePrefix(peerIP); pfx != "" {
		t.addUniqueLocked(t.clientPrefix, "client", pfx)
	}
}

func (t *usageStatsTracker) RecordPunchOutcome(rec punchAuditRecord, now time.Time) {
	if t == nil {
		return
	}
	now = now.UTC()
	t.mu.Lock()
	defer t.mu.Unlock()
	t.rotateLocked(now, true)
	t.hasActivity = true
	t.punchTotal++
	switch {
	case isSuccessOutcome(rec.Outcome):
		t.punchOK++
	case isCancelledOutcome(rec.Outcome):
		t.punchCancel++
	case rec.Outcome == "failed" || rec.Outcome == "conflict":
		t.punchFailed++
	case rec.Outcome == "v3_expired_no_report" || rec.Outcome == "v2_completed_or_expired" || rec.Outcome == "host_never_joined":
		t.punchExpired++
	default:
		t.punchOther++
	}
	t.dirty = true
}

func (t *usageStatsTracker) MaybeFlush(now time.Time) {
	if t == nil {
		return
	}
	now = now.UTC()
	t.mu.Lock()
	defer t.mu.Unlock()
	t.rotateLocked(now, true)
	if !t.dirty {
		return
	}
	interval := t.flushInterval
	if interval <= 0 {
		interval = defaultUsageFlushInterval
	}
	if now.Sub(t.lastFlush) >= interval {
		t.flushLocked(now)
	}
}

func (t *usageStatsTracker) Flush(now time.Time) {
	if t == nil {
		return
	}
	now = now.UTC()
	t.mu.Lock()
	defer t.mu.Unlock()
	t.rotateLocked(now, true)
	if t.dirty {
		t.flushLocked(now)
	}
}

func (t *usageStatsTracker) snapshotLocked(now time.Time) usageDailyRecord {
	return usageDailyRecord{
		Day:                  t.day,
		UpdatedAt:            now.UTC().Format(time.RFC3339),
		Node:                 t.node,
		ActiveHosts:          max(t.baseActiveHosts, len(t.hostSet)),
		PeakOnlineHosts:      t.peakOnline,
		ActiveResolveRooms:   max(t.baseResolveRooms, len(t.resolveRooms)),
		ActivePunchRooms:     max(t.basePunchRooms, len(t.punchRooms)),
		ActiveClientPrefixes: max(t.baseClientPrefixes, len(t.clientPrefix)),
		PunchTotal:           t.punchTotal,
		PunchOK:              t.punchOK,
		PunchFailed:          t.punchFailed,
		PunchCancelled:       t.punchCancel,
		PunchExpired:         t.punchExpired,
		PunchOther:           t.punchOther,
		Capped:               t.capped,
		Restarts:             t.restarts,
	}
}

func mergeUsageDailyRecord(prev, cur usageDailyRecord) usageDailyRecord {
	merged := cur
	merged.ActiveHosts = max(prev.ActiveHosts, cur.ActiveHosts)
	merged.PeakOnlineHosts = max(prev.PeakOnlineHosts, cur.PeakOnlineHosts)
	merged.ActiveResolveRooms = max(prev.ActiveResolveRooms, cur.ActiveResolveRooms)
	merged.ActivePunchRooms = max(prev.ActivePunchRooms, cur.ActivePunchRooms)
	merged.ActiveClientPrefixes = max(prev.ActiveClientPrefixes, cur.ActiveClientPrefixes)
	merged.PunchTotal = max(prev.PunchTotal, cur.PunchTotal)
	merged.PunchOK = max(prev.PunchOK, cur.PunchOK)
	merged.PunchFailed = max(prev.PunchFailed, cur.PunchFailed)
	merged.PunchCancelled = max(prev.PunchCancelled, cur.PunchCancelled)
	merged.PunchExpired = max(prev.PunchExpired, cur.PunchExpired)
	merged.PunchOther = max(prev.PunchOther, cur.PunchOther)
	if sum := merged.PunchOK + merged.PunchFailed + merged.PunchCancelled + merged.PunchExpired + merged.PunchOther; sum > merged.PunchTotal {
		merged.PunchTotal = sum
	}
	merged.Capped = prev.Capped || cur.Capped
	merged.Restarts = max(prev.Restarts, cur.Restarts)
	return merged
}

func (t *usageStatsTracker) flushLocked(now time.Time) {
	effectiveNow := now.UTC()
	if t.day != "" && effectiveNow.Format("2006-01-02") < t.day {
		if !t.lastFlush.IsZero() && t.lastFlush.UTC().Format("2006-01-02") >= t.day {
			effectiveNow = t.lastFlush.UTC()
		} else if dayStart, err := time.Parse("2006-01-02", t.day); err == nil {
			effectiveNow = dayStart
		}
	}
	if t.path == "" || t.day == "" {
		t.lastFlush = effectiveNow
		t.dirty = false
		return
	}
	records, err := t.loadRecordsLocked()
	if err != nil {
		if !errors.Is(err, os.ErrNotExist) {
			log.Printf("usage_stats read error (%s): %v", t.path, err)
			return
		}
		records = make(map[string]usageDailyRecord)
	}
	if !t.seededToday && t.day == t.seedDay {
		t.seededToday = true
		if prev, ok := records[t.day]; ok {
			t.applyRestartSeedLocked(prev)
		}
	}
	snap := t.snapshotLocked(effectiveNow)
	if prev, ok := records[t.day]; ok {
		snap = mergeUsageDailyRecord(prev, snap)
	}
	records[t.day] = snap

	retention := t.retentionDays
	if retention <= 0 {
		retention = defaultUsageRetentionDays
	}
	cutoff := time.Date(effectiveNow.Year(), effectiveNow.Month(), effectiveNow.Day(), 0, 0, 0, 0, time.UTC).
		AddDate(0, 0, -(retention - 1))

	days := make([]string, 0, len(records))
	for day := range records {
		parsed, err := time.Parse("2006-01-02", day)
		if err != nil || parsed.Before(cutoff) {
			continue
		}
		days = append(days, day)
	}
	sort.Strings(days)

	var buf strings.Builder
	for _, day := range days {
		encoded, err := json.Marshal(records[day])
		if err != nil {
			continue
		}
		buf.Write(encoded)
		buf.WriteByte('\n')
	}

	if err := writeFileAtomic(t.path, []byte(buf.String()), 0o644); err != nil {
		log.Printf("usage_stats write error (%s): %v", t.path, err)
		return
	}
	t.lastFlush = effectiveNow
	t.dirty = false
}

func loadUsageDailyRecords(path string) (map[string]usageDailyRecord, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	out := make(map[string]usageDailyRecord)
	for _, line := range strings.Split(string(data), "\n") {
		line = strings.TrimSpace(line)
		if line == "" {
			continue
		}
		var rec usageDailyRecord
		if err := json.Unmarshal([]byte(line), &rec); err != nil || rec.Day == "" {
			continue
		}
		out[rec.Day] = rec
	}
	return out, nil
}

func writeFileAtomic(path string, data []byte, perm os.FileMode) error {
	dir := filepath.Dir(path)
	if dir != "" && dir != "." {
		if err := os.MkdirAll(dir, 0o755); err != nil {
			return err
		}
	}
	tmp, err := os.CreateTemp(dir, ".usage-daily-*.tmp")
	if err != nil {
		return err
	}
	tmpName := tmp.Name()
	if _, err := tmp.Write(data); err != nil {
		_ = tmp.Close()
		_ = os.Remove(tmpName)
		return err
	}
	if err := tmp.Chmod(perm); err != nil {
		_ = tmp.Close()
		_ = os.Remove(tmpName)
		return err
	}
	if err := tmp.Close(); err != nil {
		_ = os.Remove(tmpName)
		return err
	}
	if err := os.Rename(tmpName, path); err != nil {
		_ = os.Remove(tmpName)
		return err
	}
	return nil
}
