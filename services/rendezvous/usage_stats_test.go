package main

import (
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
	// Check capped flag was recorded on t1
	if !t1.capped {
		t.Fatalf("expected t1 to hit maxSetEntries cap")
	}
}
