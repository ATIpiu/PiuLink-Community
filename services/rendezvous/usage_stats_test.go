package main

import (
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestUsageStatsDedupMaskingAndPrivacy(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "usage-daily.jsonl")
	tracker := newUsageStatsTracker(path, "ali-47")
	base := time.Date(2026, 12, 25, 10, 0, 0, 0, time.UTC)

	tracker.RecordPublish("room-secret-aaa", 3, base)
	tracker.RecordPublish("room-secret-aaa", 5, base.Add(time.Minute))
	tracker.RecordPublish("room-secret-bbb", 4, base.Add(2*time.Minute))

	tracker.RecordResolve("room-secret-aaa", "203.0.113.11", base)
	tracker.RecordResolve("room-secret-aaa", "203.0.113.99", base) // same /24
	tracker.RecordPunchOpen("room-secret-aaa", "198.51.100.7", base)
	tracker.RecordPunchOpen("room-secret-bbb", "203.0.113.42", base) // same /24 as above

	tracker.RecordPunchOutcome(punchAuditRecord{Outcome: "ok"}, base)
	tracker.RecordPunchOutcome(punchAuditRecord{Outcome: "failed"}, base)
	tracker.RecordPunchOutcome(punchAuditRecord{Outcome: "cancelled"}, base)
	tracker.RecordPunchOutcome(punchAuditRecord{Outcome: "host_never_joined"}, base)
	tracker.Flush(base)

	raw, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("read usage file: %v", err)
	}
	content := string(raw)
	for _, secret := range []string{"room-secret-aaa", "room-secret-bbb", "203.0.113.11", "198.51.100.7"} {
		if strings.Contains(content, secret) {
			t.Fatalf("usage file leaked raw identifier %q: %s", secret, content)
		}
	}

	records, err := loadUsageDailyRecords(path)
	if err != nil {
		t.Fatalf("load usage records: %v", err)
	}
	rec, ok := records["2026-12-25"]
	if !ok {
		t.Fatalf("missing day record: %+v", records)
	}
	if rec.Node != "ali-47" {
		t.Fatalf("unexpected node: %q", rec.Node)
	}
	if rec.ActiveHosts != 2 || rec.PeakOnlineHosts != 5 {
		t.Fatalf("unexpected host stats: %+v", rec)
	}
	if rec.ActiveResolveRooms != 1 || rec.ActivePunchRooms != 2 || rec.ActiveClientPrefixes != 2 {
		t.Fatalf("unexpected client/room stats: %+v", rec)
	}
	if rec.PunchTotal != 4 || rec.PunchOK != 1 || rec.PunchFailed != 1 || rec.PunchCancelled != 1 || rec.PunchExpired != 1 {
		t.Fatalf("unexpected punch outcome stats: %+v", rec)
	}
}

func TestUsageStatsDayRolloverAndRetention(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "usage-daily.jsonl")
	tracker := newUsageStatsTracker(path, "node-a")
	tracker.retentionDays = 2

	day1 := time.Date(2026, 12, 23, 23, 55, 0, 0, time.UTC)
	day2 := time.Date(2026, 12, 24, 0, 5, 0, 0, time.UTC)
	day3 := time.Date(2026, 12, 25, 0, 5, 0, 0, time.UTC)

	tracker.RecordPublish("room-1", 1, day1)
	tracker.RecordPublish("room-2", 2, day2) // flushes day1 and rotates
	tracker.RecordPublish("room-3", 3, day3) // flushes day2 and rotates
	tracker.Flush(day3)                      // flushes day3 and prunes day1

	records, err := loadUsageDailyRecords(path)
	if err != nil {
		t.Fatalf("load usage records: %v", err)
	}
	if _, exists := records["2026-12-23"]; exists {
		t.Fatalf("expected day1 to be pruned under retention=2: %+v", records)
	}
	if records["2026-12-24"].ActiveHosts != 1 || records["2026-12-25"].ActiveHosts != 1 {
		t.Fatalf("unexpected retained records: %+v", records)
	}
}

func TestUsageStatsRestartSeedAndCap(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "usage-daily.jsonl")
	today := time.Now().UTC()
	day := today.Format("2006-01-02")

	t1 := newUsageStatsTracker(path, "node-a")
	t1.maxSetEntries = 1
	t1.RecordPublish("r1", 7, today)
	t1.RecordPublish("r2", 7, today) // hits cap
	t1.RecordPunchOutcome(punchAuditRecord{Outcome: "ok"}, today)
	t1.Flush(today)

	t2 := newUsageStatsTracker(path, "node-a")
	t2.RecordPublish("r3", 4, today)
	t2.RecordPunchOutcome(punchAuditRecord{Outcome: "failed"}, today)
	t2.Flush(today)

	records, err := loadUsageDailyRecords(path)
	if err != nil {
		t.Fatalf("load usage records: %v", err)
	}
	rec := records[day]
	if rec.Restarts != 1 {
		t.Fatalf("expected restarts=1, got %+v", rec)
	}
	if rec.PeakOnlineHosts != 7 {
		t.Fatalf("expected peak preserved=7, got %+v", rec)
	}
	if rec.PunchTotal != 2 || rec.PunchOK != 1 || rec.PunchFailed != 1 {
		t.Fatalf("expected cumulative punch totals across restart, got %+v", rec)
	}
	// Check capped flag was recorded on t1 and preserved across restart
	if !t1.capped {
		t.Fatalf("expected t1 to hit maxSetEntries cap")
	}
	if !rec.Capped {
		t.Fatalf("expected Capped=true to be preserved across restart, got %+v", rec)
	}
}

func TestUsageStatsSameDayRestartPreservesUVAndCapped(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "usage-daily.jsonl")
	today := time.Now().UTC()
	day := today.Format("2006-01-02")

	// First process builds UV counts and hits maxSetEntries cap.
	t1 := newUsageStatsTracker(path, "node-a")
	t1.maxSetEntries = 3
	t1.RecordPublish("host-1", 3, today)
	t1.RecordPublish("host-2", 3, today)
	t1.RecordPublish("host-3", 3, today)
	t1.RecordPublish("host-4", 4, today) // triggers Capped=true
	t1.RecordResolve("room-1", "203.0.113.10", today)
	t1.RecordResolve("room-2", "198.51.100.20", today)
	t1.RecordPunchOpen("room-1", "192.0.2.30", today)
	t1.RecordPunchOpen("room-2", "203.0.113.40", today)
	t1.Flush(today)

	// Same-day restart with zero new traffic must preserve UV counts and Capped.
	t2 := newUsageStatsTracker(path, "node-a")
	t2.Flush(today)

	records, err := loadUsageDailyRecords(path)
	if err != nil {
		t.Fatalf("load usage records after empty restart: %v", err)
	}
	rec := records[day]
	if rec.Restarts != 1 {
		t.Fatalf("expected restarts=1, got %+v", rec)
	}
	if rec.ActiveHosts != 3 || rec.ActiveResolveRooms != 2 || rec.ActivePunchRooms != 2 || rec.ActiveClientPrefixes != 3 {
		t.Fatalf("same-day restart overwrote UV counts: %+v", rec)
	}
	if !rec.Capped {
		t.Fatalf("same-day restart dropped Capped flag: %+v", rec)
	}

	// Second same-day restart with fewer events keeps pre-restart floor,
	// while exceeding pre-restart count advances the UV count.
	t3 := newUsageStatsTracker(path, "node-a")
	t3.RecordPublish("host-a", 2, today)
	t3.RecordPublish("host-b", 2, today)
	t3.RecordPublish("host-c", 2, today)
	t3.RecordPublish("host-d", 2, today) // 4 > previous 3
	t3.RecordResolve("room-a", "203.0.113.1", today)
	t3.Flush(today)

	records, err = loadUsageDailyRecords(path)
	if err != nil {
		t.Fatalf("load usage records after second restart: %v", err)
	}
	rec = records[day]
	if rec.Restarts != 2 {
		t.Fatalf("expected restarts=2, got %+v", rec)
	}
	if rec.ActiveHosts != 4 {
		t.Fatalf("expected ActiveHosts to advance to 4, got %+v", rec)
	}
	if rec.ActiveResolveRooms != 2 || rec.ActivePunchRooms != 2 || rec.ActiveClientPrefixes != 3 {
		t.Fatalf("expected other UV floors preserved, got %+v", rec)
	}
	if !rec.Capped {
		t.Fatalf("expected Capped=true preserved after second restart: %+v", rec)
	}

	// Next-day rollover must reset UV bases and Capped cleanly.
	tomorrow := today.Add(24 * time.Hour)
	tomorrowDay := tomorrow.Format("2006-01-02")
	t3.RecordPublish("host-next-day", 1, tomorrow)
	t3.Flush(tomorrow)

	records, err = loadUsageDailyRecords(path)
	if err != nil {
		t.Fatalf("load usage records after rollover: %v", err)
	}
	nextRec := records[tomorrowDay]
	if nextRec.ActiveHosts != 1 || nextRec.ActiveResolveRooms != 0 || nextRec.ActivePunchRooms != 0 || nextRec.ActiveClientPrefixes != 0 {
		t.Fatalf("expected next day UV counts reset, got %+v", nextRec)
	}
	if nextRec.Capped || nextRec.Restarts != 0 {
		t.Fatalf("expected next day Capped=false and Restarts=0, got %+v", nextRec)
	}
}

func TestUsageStatsCappedTransitionMarksDirtyAndFlushes(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "usage-daily.jsonl")
	base := time.Date(2026, 12, 25, 10, 0, 0, 0, time.UTC)

	tracker := newUsageStatsTracker(path, "node-cap")
	tracker.maxSetEntries = 1
	tracker.RecordPublish("host-1", 2, base)
	tracker.Flush(base)

	records, err := loadUsageDailyRecords(path)
	if err != nil {
		t.Fatalf("load usage records after first flush: %v", err)
	}
	if records["2026-12-25"].Capped {
		t.Fatalf("expected Capped=false before cap hit, got %+v", records["2026-12-25"])
	}

	// Hit cap with the same onlineHosts so only capped transitions false -> true.
	tracker.RecordPublish("host-2", 2, base.Add(time.Minute))
	if !tracker.capped || !tracker.dirty {
		t.Fatalf("expected capped=true and dirty=true on cap transition, got capped=%v dirty=%v", tracker.capped, tracker.dirty)
	}
	tracker.MaybeFlush(base.Add(defaultUsageFlushInterval + time.Minute))
	if tracker.dirty {
		t.Fatalf("expected dirty=false after MaybeFlush")
	}

	records, err = loadUsageDailyRecords(path)
	if err != nil {
		t.Fatalf("load usage records after cap flush: %v", err)
	}
	if !records["2026-12-25"].Capped {
		t.Fatalf("expected Capped=true flushed to disk, got %+v", records["2026-12-25"])
	}

	// Subsequent cap hits after capped is already true should not re-dirty.
	tracker.RecordPublish("host-3", 2, base.Add(defaultUsageFlushInterval+2*time.Minute))
	if tracker.dirty {
		t.Fatalf("expected repeated cap hit while already capped not to re-dirty")
	}
}

func TestUsageStatsOutOfOrderAcrossUTCMidnight(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "usage-daily.jsonl")
	tracker := newUsageStatsTracker(path, "node-ooo")

	day1Late := time.Date(2026, 12, 24, 23, 59, 59, 0, time.UTC)
	day2Early := time.Date(2026, 12, 25, 0, 0, 1, 0, time.UTC)
	day2Later := time.Date(2026, 12, 25, 0, 0, 5, 0, time.UTC)

	tracker.RecordPublish("host-d1-a", 4, day1Late)
	tracker.RecordPublish("host-d1-b", 4, day1Late)
	tracker.RecordPunchOutcome(punchAuditRecord{Outcome: "ok"}, day1Late)
	tracker.RecordPunchOutcome(punchAuditRecord{Outcome: "ok"}, day1Late)

	// Cross UTC midnight to day 2; day 1 is flushed and day 2 becomes active.
	tracker.RecordPublish("host-d2-a", 2, day2Early)
	tracker.RecordPunchOutcome(punchAuditRecord{Outcome: "ok"}, day2Early)

	// Out-of-order events carrying day 1 timestamps arrive after day 2 started.
	tracker.RecordPunchOutcome(punchAuditRecord{Outcome: "failed"}, day1Late)
	tracker.RecordOnlineHosts(3, day1Late)
	tracker.MaybeFlush(day1Late)
	tracker.Flush(day1Late)

	// Further day 2 activity and final flush.
	tracker.RecordPunchOutcome(punchAuditRecord{Outcome: "cancelled"}, day2Later)
	tracker.Flush(day2Later)

	records, err := loadUsageDailyRecords(path)
	if err != nil {
		t.Fatalf("load usage records: %v", err)
	}
	r1 := records["2026-12-24"]
	if r1.ActiveHosts != 2 || r1.PeakOnlineHosts != 4 || r1.PunchTotal != 2 || r1.PunchOK != 2 || r1.PunchFailed != 0 {
		t.Fatalf("day 1 record corrupted by out-of-order event: %+v", r1)
	}
	r2 := records["2026-12-25"]
	if r2.ActiveHosts != 1 || r2.PeakOnlineHosts != 3 || r2.PunchTotal != 3 || r2.PunchOK != 1 || r2.PunchFailed != 1 || r2.PunchCancelled != 1 {
		t.Fatalf("day 2 record lost baseline or miscounted: %+v", r2)
	}
	if sum := r2.PunchOK + r2.PunchFailed + r2.PunchCancelled + r2.PunchExpired + r2.PunchOther; sum > r2.PunchTotal {
		t.Fatalf("sub-buckets (%d) exceed PunchTotal (%d): %+v", sum, r2.PunchTotal, r2)
	}

	// Also verify mergeUsageDailyRecord never lets sub-buckets exceed PunchTotal.
	merged := mergeUsageDailyRecord(
		usageDailyRecord{Day: "2026-12-24", PunchTotal: 10, PunchOK: 10},
		usageDailyRecord{Day: "2026-12-24", PunchTotal: 1, PunchFailed: 1},
	)
	if merged.PunchTotal != 11 || merged.PunchOK != 10 || merged.PunchFailed != 1 {
		t.Fatalf("expected merged PunchTotal >= sub-bucket sum (11), got %+v", merged)
	}
}

func TestUsageStatsTransientReadErrorPreservesHistory(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "usage-daily.jsonl")
	today := time.Now().UTC()
	todayDay := today.Format("2006-01-02")
	yesterday := today.AddDate(0, 0, -1)
	yesterdayDay := yesterday.Format("2006-01-02")

	// Seed persisted history with yesterday + today.
	seed := newUsageStatsTracker(path, "node-io")
	seed.RecordPublish("hist-host-1", 5, yesterday)
	seed.RecordPunchOutcome(punchAuditRecord{Outcome: "ok"}, yesterday)
	seed.RecordPublish("today-host-1", 3, today)
	seed.RecordPunchOutcome(punchAuditRecord{Outcome: "ok"}, today)
	seed.Flush(today)

	// Simulate a restarted tracker whose flush hits a transient read I/O error.
	t1 := newUsageStatsTracker(path, "node-io")
	transientErr := errors.New("simulated transient EIO")
	t1.loadRecords = func(string) (map[string]usageDailyRecord, error) {
		return nil, transientErr
	}
	t1.RecordPublish("today-host-2", 4, today)
	t1.RecordPunchOutcome(punchAuditRecord{Outcome: "failed"}, today)
	t1.Flush(today)

	// Flush must have aborted without clearing dirty or wiping yesterday's history.
	if !t1.dirty {
		t.Fatalf("expected dirty=true to remain set after transient read error")
	}
	onDisk, err := loadUsageDailyRecords(path)
	if err != nil {
		t.Fatalf("read persisted history after failed flush: %v", err)
	}
	if onDisk[yesterdayDay].ActiveHosts != 1 || onDisk[yesterdayDay].PunchTotal != 1 {
		t.Fatalf("yesterday history was overwritten on transient read error: %+v", onDisk)
	}
	if onDisk[todayDay].PunchTotal != 1 {
		t.Fatalf("expected today record unchanged on disk during transient error, got %+v", onDisk[todayDay])
	}

	// Once the transient read error clears, the next flush preserves history and persists new counts.
	t1.loadRecords = nil
	t1.Flush(today)
	if t1.dirty {
		t.Fatalf("expected dirty=false after successful recovery flush")
	}
	onDisk, err = loadUsageDailyRecords(path)
	if err != nil {
		t.Fatalf("read persisted history after recovery flush: %v", err)
	}
	if onDisk[yesterdayDay].ActiveHosts != 1 || onDisk[yesterdayDay].PunchTotal != 1 {
		t.Fatalf("yesterday history missing after recovery flush: %+v", onDisk)
	}
	if onDisk[todayDay].PunchTotal != 2 || onDisk[todayDay].PunchOK != 1 || onDisk[todayDay].PunchFailed != 1 || onDisk[todayDay].Restarts != 1 {
		t.Fatalf("unexpected today record after recovery flush: %+v", onDisk[todayDay])
	}

	// Also verify a transient read error during startup seed recovers on first readable flush.
	t2 := &usageStatsTracker{
		path:          path,
		node:          "node-io",
		retentionDays: defaultUsageRetentionDays,
		flushInterval: defaultUsageFlushInterval,
		maxSetEntries: defaultUsageMaxSetEntries,
		now:           func() time.Time { return today },
		loadRecords: func(string) (map[string]usageDailyRecord, error) {
			return nil, transientErr
		},
		hostSet:      make(map[uint64]struct{}),
		resolveRooms: make(map[uint64]struct{}),
		punchRooms:   make(map[uint64]struct{}),
		clientPrefix: make(map[uint64]struct{}),
	}
	t2.rotateLocked(today, false)
	t2.seedDay = t2.day
	t2.seedRestartCountLocked()
	if t2.seededToday {
		t.Fatalf("expected seededToday=false when startup seed hits transient read error")
	}
	t2.RecordPunchOutcome(punchAuditRecord{Outcome: "cancelled"}, today)
	t2.loadRecords = nil
	t2.Flush(today)

	onDisk, err = loadUsageDailyRecords(path)
	if err != nil {
		t.Fatalf("read persisted history after startup-seed recovery: %v", err)
	}
	if onDisk[todayDay].Restarts != 2 || onDisk[todayDay].PunchTotal != 3 || onDisk[todayDay].PunchOK != 1 || onDisk[todayDay].PunchFailed != 1 || onDisk[todayDay].PunchCancelled != 1 {
		t.Fatalf("expected startup seed to recover on first readable flush, got %+v", onDisk[todayDay])
	}
}
