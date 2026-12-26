package main

import (
	"context"
	"net"
	"net/http"
	"net/http/httptest"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"
)

func TestHostInvite(t *testing.T) {
	now := time.Now()
	d := directory{rooms: map[string]entry{}, now: func() time.Time { return now }}
	owner := strings.Repeat("a", 64)
	id := "12345678-1234-1234-1234-123456789abc"
	room := roomKey(owner, id)
	if room != "459617d8c4ee175243e93401e6f519aac468220ae2e04d14fae2457320c2ff53" {
		t.Fatal("room derivation differs from client protocol")
	}
	call := func(path, key, body string, want int) string {
		t.Helper()
		req := httptest.NewRequest("POST", prefix+"v1/"+path, strings.NewReader(body))
		req.Header.Set("Authorization", "Bearer "+key)
		w := httptest.NewRecorder()
		d.ServeHTTP(w, req)
		if w.Code != want {
			t.Fatalf("%s: got %d, want %d", path, w.Code, want)
		}
		return w.Body.String()
	}
	doc := `{"hostId":"` + id + `","addresses":["192.168.1.2","2001:db8::2"]}`
	call("resolve", room, "", 404)
	call("publish", owner, doc, 204)
	call("publish", room, strings.Replace(doc, "192.168.1.2", "192.168.2.2", 1), 204)
	if got := call("resolve", room, "", 200); !strings.Contains(got, "192.168.1.2") {
		t.Fatal("reader overwrote host")
	}
	call("publish", owner, strings.Replace(doc, "192.168.1.2", "127.0.0.1", 1), 400)
	call("publish", owner, doc+doc, 400)
	call("publish", owner, strings.Repeat(" ", 2050)+doc, 400)
	call("resolve", owner, "", 404)
	call("relay", room, "", 404)
	now = now.Add(lease)
	call("resolve", room, "", 404)
	call("publish", owner, doc, 204)
	call("resolve", room, "", 200)
}

func TestRevokeRoomRequiresOwnerAndClearsPunchState(t *testing.T) {
	now := time.Now()
	d := directory{rooms: map[string]entry{}, now: func() time.Time { return now }}
	owner := strings.Repeat("a", 64)
	otherOwner := strings.Repeat("b", 64)
	id := "12345678-1234-1234-1234-123456789abc"
	otherID := "12345678-1234-1234-1234-123456789abd"
	room := roomKey(owner, id)
	otherRoom := roomKey(otherOwner, otherID)

	// Isolate package-level punch state for this test.
	savedCalls := punches.calls
	savedHosts := punches.hosts
	savedHostWake := punches.hostWake
	punches.Lock()
	punches.calls = map[string]*call{}
	punches.hosts = map[string]hostPoll{}
	punches.hostWake = map[string]chan struct{}{}
	punches.Unlock()
	t.Cleanup(func() {
		punches.Lock()
		punches.calls = savedCalls
		punches.hosts = savedHosts
		punches.hostWake = savedHostWake
		punches.Unlock()
	})

	callAPI := func(method, path, key, body string, want int) {
		t.Helper()
		req := httptest.NewRequest(method, prefix+path, strings.NewReader(body))
		if key != "" {
			req.Header.Set("Authorization", "Bearer "+key)
		}
		w := httptest.NewRecorder()
		d.ServeHTTP(w, req)
		if w.Code != want {
			t.Fatalf("%s %s: got %d, want %d", method, path, w.Code, want)
		}
	}

	// Publish both rooms and seed host poll + pending call state.
	callAPI("POST", "v1/publish", owner, `{"hostId":"`+id+`","addresses":["192.168.1.2"]}`, 204)
	callAPI("POST", "v1/publish", otherOwner, `{"hostId":"`+otherID+`","addresses":["192.168.1.3"]}`, 204)

	hostWake := make(chan struct{})
	v3Wake0 := make(chan struct{})
	v3Wake1 := make(chan struct{})
	punches.Lock()
	punches.hosts[room] = hostPoll{cert: "dummy", until: now.Add(time.Minute)}
	punches.hosts[otherRoom] = hostPoll{cert: "dummy2", until: now.Add(time.Minute)}
	punches.hostWake[room] = hostWake
	punches.calls[strings.Repeat("1", 32)] = &call{
		room:    room,
		expires: now.Add(time.Minute),
		v3Wake:  [2]chan struct{}{v3Wake0, v3Wake1},
	}
	punches.calls[strings.Repeat("2", 32)] = &call{
		room:    otherRoom,
		expires: now.Add(time.Minute),
	}
	punches.Unlock()

	// Auth and input validation failures.
	callAPI("DELETE", "v1/revoke", owner, `{"hostId":"`+id+`"}`, 404)
	callAPI("POST", "v1/revoke", "", `{"hostId":"`+id+`"}`, 401)
	callAPI("POST", "v1/revoke", "not-a-valid-token", `{"hostId":"`+id+`"}`, 401)
	callAPI("POST", "v1/revoke", owner, `{"hostId":"bad-uuid"}`, 400)
	callAPI("POST", "v1/revoke", owner, `{"hostId":"`+id+`","extra":true}`, 400)
	callAPI("POST", "v1/revoke", owner, `{"hostId":"`+id+`"}{}`, 400)

	// Unauthorized callers (holding only the public room key, or another owner) cannot revoke the room.
	callAPI("POST", "v1/revoke", room, `{"hostId":"`+id+`"}`, 204)
	callAPI("POST", "v1/revoke", otherOwner, `{"hostId":"`+id+`"}`, 204)
	callAPI("POST", "v1/resolve", room, "", 200)
	punches.Lock()
	if _, ok := punches.hosts[room]; !ok {
		punches.Unlock()
		t.Fatal("unauthorized revoke removed host poll state")
	}
	punches.Unlock()

	// Authorized owner revokes the room.
	callAPI("POST", "v1/revoke", owner, `{"hostId":"`+id+`"}`, 204)
	// Idempotent second revoke also returns 204.
	callAPI("POST", "v1/revoke", owner, `{"hostId":"`+id+`"}`, 204)

	// Target room, host poll, and pending call are all cleared immediately.
	callAPI("POST", "v1/resolve", room, "", 404)
	callAPI("POST", "v2/identity", room, "", 404)
	select {
	case <-hostWake:
	default:
		t.Fatal("revoke did not wake long-polling host")
	}
	select {
	case <-v3Wake0:
	default:
		t.Fatal("revoke did not wake v3 role 0 waiter")
	}
	select {
	case <-v3Wake1:
	default:
		t.Fatal("revoke did not wake v3 role 1 waiter")
	}
	punches.Lock()
	if _, ok := punches.hosts[room]; ok {
		punches.Unlock()
		t.Fatal("revoke did not delete host poll state")
	}
	if _, ok := punches.calls[strings.Repeat("1", 32)]; ok {
		punches.Unlock()
		t.Fatal("revoke did not delete pending call for room")
	}
	// Unrelated room remains intact.
	if _, ok := punches.hosts[otherRoom]; !ok {
		punches.Unlock()
		t.Fatal("revoke affected unrelated room host poll state")
	}
	if _, ok := punches.calls[strings.Repeat("2", 32)]; !ok {
		punches.Unlock()
		t.Fatal("revoke affected unrelated room call")
	}
	punches.Unlock()
	callAPI("POST", "v1/resolve", otherRoom, "", 200)
}

func TestResolvePeerIPFailClosed(t *testing.T) {
	// Empty RemoteAddr must fail-closed and never trust X-PiuLink-Peer.
	req := httptest.NewRequest("POST", prefix+"v1/resolve", nil)
	req.RemoteAddr = ""
	req.Header.Set("X-PiuLink-Peer", "203.0.113.10")
	if got := resolvePeerIP(req); got != "" {
		t.Fatalf("empty RemoteAddr trusted X-PiuLink-Peer: got %q, want empty", got)
	}

	// Unparseable RemoteAddr must also fail-closed.
	req = httptest.NewRequest("POST", prefix+"v1/resolve", nil)
	req.RemoteAddr = "not-an-ip"
	req.Header.Set("X-PiuLink-Peer", "203.0.113.10")
	if got := resolvePeerIP(req); got != "" {
		t.Fatalf("unparseable RemoteAddr trusted X-PiuLink-Peer: got %q, want empty", got)
	}

	// Untrusted public RemoteAddr must ignore X-PiuLink-Peer.
	req = httptest.NewRequest("POST", prefix+"v1/resolve", nil)
	req.RemoteAddr = "198.51.100.7:44321"
	req.Header.Set("X-PiuLink-Peer", "203.0.113.10")
	if got := resolvePeerIP(req); got != "198.51.100.7" {
		t.Fatalf("untrusted RemoteAddr got %q, want 198.51.100.7", got)
	}

	// Loopback RemoteAddr honors X-PiuLink-Peer.
	req = httptest.NewRequest("POST", prefix+"v1/resolve", nil)
	req.RemoteAddr = "127.0.0.1:54321"
	req.Header.Set("X-PiuLink-Peer", "203.0.113.10")
	if got := resolvePeerIP(req); got != "203.0.113.10" {
		t.Fatalf("loopback RemoteAddr got %q, want 203.0.113.10", got)
	}
}

func TestServeHTTPWithGracefulShutdownFlushesUsageStats(t *testing.T) {
	dir := t.TempDir()
	statsPath := filepath.Join(dir, "usage-daily.jsonl")
	stats := newUsageStatsTracker(statsPath, "test-node")

	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatalf("listen: %v", err)
	}

	inHandler := make(chan struct{})
	releaseHandler := make(chan struct{})
	mux := http.NewServeMux()
	mux.HandleFunc("/work", func(w http.ResponseWriter, r *http.Request) {
		close(inHandler)
		<-releaseHandler
		stats.RecordPublish("room-shutdown-test", 1, time.Now().UTC())
		w.WriteHeader(http.StatusNoContent)
	})

	ctx, cancel := context.WithCancel(context.Background())
	server := &http.Server{Handler: mux}

	done := make(chan error, 1)
	go func() {
		done <- serveHTTPWithGracefulShutdown(ctx, server, ln, stats, 5*time.Second, nil, nil)
	}()

	reqDone := make(chan int, 1)
	go func() {
		resp, reqErr := http.Get("http://" + ln.Addr().String() + "/work")
		if reqErr != nil {
			reqDone <- 0
			return
		}
		_ = resp.Body.Close()
		reqDone <- resp.StatusCode
	}()

	select {
	case <-inHandler:
	case <-time.After(2 * time.Second):
		t.Fatal("request did not reach handler")
	}

	// Trigger graceful shutdown while the request is in flight.
	cancel()
	time.Sleep(30 * time.Millisecond)
	close(releaseHandler)

	if code := <-reqDone; code != http.StatusNoContent {
		t.Fatalf("in-flight request status = %d, want 204", code)
	}
	if err := <-done; err != nil {
		t.Fatalf("graceful shutdown returned error: %v", err)
	}

	records, err := loadUsageDailyRecords(statsPath)
	if err != nil {
		t.Fatalf("expected usage stats flushed on shutdown: %v", err)
	}
	day := time.Now().UTC().Format("2006-01-02")
	if rec, ok := records[day]; !ok || rec.ActiveHosts != 1 {
		t.Fatalf("expected flushed usage record with ActiveHosts=1, got %+v", records)
	}
}

func TestServeHTTPWithGracefulShutdownWaitsForBackgroundGoroutinesBeforeFlush(t *testing.T) {
	dir := t.TempDir()
	statsPath := filepath.Join(dir, "usage-daily.jsonl")
	stats := newUsageStatsTracker(statsPath, "test-node-bg")

	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatalf("listen: %v", err)
	}

	ctx, cancel := context.WithCancel(context.Background())
	bgCtx, cancelBg := context.WithCancel(ctx)
	server := &http.Server{Handler: http.NewServeMux()}

	bgStarted := make(chan struct{})
	releaseBg := make(chan struct{})
	var bgWG sync.WaitGroup
	bgWG.Add(1)
	go func() {
		defer bgWG.Done()
		close(bgStarted)
		<-bgCtx.Done()
		<-releaseBg
		stats.RecordPunchOutcome(punchAuditRecord{Outcome: "host_never_joined"}, time.Now().UTC())
	}()

	<-bgStarted
	done := make(chan error, 1)
	go func() {
		done <- serveHTTPWithGracefulShutdown(ctx, server, ln, stats, 5*time.Second, cancelBg, &bgWG)
	}()

	// Trigger graceful shutdown; HTTP server drains immediately, but shutdown
	// must wait for the tracked background goroutine before calling Flush.
	cancel()
	select {
	case err := <-done:
		t.Fatalf("shutdown returned before background goroutine finished (err=%v)", err)
	case <-time.After(60 * time.Millisecond):
	}

	close(releaseBg)
	if err := <-done; err != nil {
		t.Fatalf("graceful shutdown returned error: %v", err)
	}

	records, err := loadUsageDailyRecords(statsPath)
	if err != nil {
		t.Fatalf("expected usage stats flushed after background goroutine exit: %v", err)
	}
	day := time.Now().UTC().Format("2006-01-02")
	rec, ok := records[day]
	if !ok || rec.PunchTotal != 1 || rec.PunchExpired != 1 {
		t.Fatalf("expected background goroutine stats included in final flush, got %+v", records)
	}
}
