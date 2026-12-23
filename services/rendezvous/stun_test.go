package main

import (
	"fmt"
	"testing"
	"time"
)

func TestAllowSTUNPeerKeepsSeenIPsAndEvictsAtTableCap(t *testing.T) {
	counts := make(map[string]int, maxSTUNPeers)
	counts["198.51.100.1"] = 5
	for i := 1; i < maxSTUNPeers; i++ {
		counts[fmt.Sprintf("203.0.113.%d.%d", i/256, i%256)] = 1
	}
	if !allowSTUNPeer(counts, "198.51.100.1") {
		t.Fatal("already-seen IP under per-IP quota must still be allowed when table is full")
	}
	if !allowSTUNPeer(counts, "198.51.100.250") {
		t.Fatal("unseen IP must be allowed by evicting a single-packet entry when table reaches cap")
	}
	if len(counts) >= maxSTUNPeers {
		t.Fatalf("expected eviction to free a slot below %d, got %d", maxSTUNPeers, len(counts))
	}
	counts["198.51.100.1"] = stunPerIPLimit
	if allowSTUNPeer(counts, "198.51.100.1") {
		t.Fatalf("seen IP at per-IP quota (%d) must be rejected", stunPerIPLimit)
	}
}

func TestDirectoryPruneExpiredRemovesRoomsAndWebRooms(t *testing.T) {
	base := time.Unix(1_700_000_000, 0)
	d := &directory{
		rooms: map[string]entry{
			"expired": {until: base.Add(-time.Second)},
			"active":  {until: base.Add(30 * time.Second)},
		},
		webRooms: map[string]*webRoom{
			"web-expired": {until: base},
			"web-active":  {until: base.Add(30 * time.Second)},
		},
		now: func() time.Time { return base },
	}
	d.pruneExpired(base)
	if _, ok := d.rooms["expired"]; ok {
		t.Fatal("expired room was not pruned")
	}
	if _, ok := d.rooms["active"]; !ok {
		t.Fatal("active room was pruned")
	}
	if _, ok := d.webRooms["web-expired"]; ok {
		t.Fatal("expired webRoom was not pruned")
	}
	if _, ok := d.webRooms["web-active"]; !ok {
		t.Fatal("active webRoom was pruned")
	}
}
