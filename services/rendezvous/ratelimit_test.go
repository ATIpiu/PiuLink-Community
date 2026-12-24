package main

import (
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

func TestIPRateLimiterWindowAndCap(t *testing.T) {
	now := time.Unix(1_700_000_000, 0)
	lim := newIPRateLimiter(2, time.Minute, 2)

	if ok, _ := lim.allow("203.0.113.10", now); !ok {
		t.Fatal("first request should be allowed")
	}
	if ok, _ := lim.allow("203.0.113.10", now); !ok {
		t.Fatal("second request should be allowed")
	}
	if ok, retry := lim.allow("203.0.113.10", now); ok || retry <= 0 {
		t.Fatalf("third request should be rate limited, got ok=%v retry=%v", ok, retry)
	}

	// Second distinct IP fits inside maxEntries=2.
	if ok, _ := lim.allow("203.0.113.11", now); !ok {
		t.Fatal("second IP should be allowed")
	}
	// Third distinct IP rejected while table is saturated.
	if ok, _ := lim.allow("203.0.113.12", now); ok {
		t.Fatal("saturated limiter should shed new unknown IPs")
	}

	// After window expires, quotas reset and stale entries are reclaimed.
	now = now.Add(61 * time.Second)
	if ok, _ := lim.allow("203.0.113.10", now); !ok {
		t.Fatal("request after window reset should be allowed")
	}
	if ok, _ := lim.allow("203.0.113.12", now); !ok {
		t.Fatal("new IP should be allowed after expired entries are pruned")
	}
}

func TestIPRateLimiterAggregatesIPv6ToSlash64(t *testing.T) {
	now := time.Unix(1_700_000_000, 0)
	lim := newIPRateLimiter(2, time.Minute, 4)

	if ok, _ := lim.allow("2001:db8:abcd:1234::1", now); !ok {
		t.Fatal("first IPv6 host in /64 should be allowed")
	}
	if ok, _ := lim.allow("2001:db8:abcd:1234::2", now); !ok {
		t.Fatal("second IPv6 host in same /64 should share quota")
	}
	if ok, _ := lim.allow("2001:db8:abcd:1234::ffff", now); ok {
		t.Fatal("third IPv6 host in same /64 must be rate limited")
	}
	if ok, _ := lim.allow("2001:db8:abcd:5678::1", now); !ok {
		t.Fatal("different /64 prefix should have its own bucket")
	}
}

func TestIPRateLimiterCollapsesInvalidPeerKeys(t *testing.T) {
	now := time.Unix(1_700_000_000, 0)
	lim := newIPRateLimiter(2, time.Minute, 4)

	if got := normalizePeerKey("not-an-ip-1"); got != "invalid" {
		t.Fatalf("normalizePeerKey non-IP = %q, want %q", got, "invalid")
	}
	if got := normalizePeerKey("spoofed;header=value"); got != "invalid" {
		t.Fatalf("normalizePeerKey non-IP = %q, want %q", got, "invalid")
	}
	if ok, _ := lim.allow("arbitrary-1", now); !ok {
		t.Fatal("first invalid peer key should be allowed")
	}
	if ok, _ := lim.allow("arbitrary-2", now); !ok {
		t.Fatal("second invalid peer key should share the invalid bucket")
	}
	if ok, _ := lim.allow("arbitrary-3", now); ok {
		t.Fatal("third invalid peer key must be rate limited in the shared invalid bucket")
	}
	if len(lim.buckets) != 1 {
		t.Fatalf("expected 1 collapsed bucket for invalid peer keys, got %d", len(lim.buckets))
	}
	if ok, _ := lim.allow("203.0.113.55", now); !ok {
		t.Fatal("valid IP must not be crowded out by non-IP strings")
	}
}

func TestV2OpenRateLimitedByPeerIP(t *testing.T) {
	now := time.Unix(1_700_000_000, 0)
	d := &directory{rooms: map[string]entry{}, webRooms: map[string]*webRoom{}, now: func() time.Time { return now }}
	state := &punchState{calls: map[string]*call{}, hosts: map[string]hostPoll{}, hostWake: map[string]chan struct{}{}}
	room := strings.Repeat("a", 64)

	for i := 0; i < 20; i++ {
		r := httptest.NewRequest("POST", prefix+"v2/open", strings.NewReader(`{}`))
		r.RemoteAddr = "127.0.0.1:12345"
		r.Header.Set("X-PiuLink-Peer", "198.51.100.7")
		w := httptest.NewRecorder()
		state.serve(w, r, room, d)
		if w.Code != http.StatusNotFound {
			t.Fatalf("request %d returned %d want 404 before limit", i, w.Code)
		}
	}

	r := httptest.NewRequest("POST", prefix+"v2/open", strings.NewReader(`{}`))
	r.RemoteAddr = "127.0.0.1:12345"
	r.Header.Set("X-PiuLink-Peer", "198.51.100.7")
	w := httptest.NewRecorder()
	state.serve(w, r, room, d)
	if w.Code != http.StatusTooManyRequests || w.Header().Get("Retry-After") == "" {
		t.Fatalf("expected 429 with Retry-After, got %d (%q)", w.Code, w.Header().Get("Retry-After"))
	}
}

func TestUntrustedRemoteIgnoresXPiuLinkPeer(t *testing.T) {
	r := httptest.NewRequest("POST", prefix+"v2/open", nil)
	r.RemoteAddr = "203.0.113.99:44321"
	r.Header.Set("X-PiuLink-Peer", "198.51.100.1")
	if got := resolvePeerIP(r); got != "203.0.113.99" {
		t.Fatalf("untrusted remote should ignore X-PiuLink-Peer, got %q", got)
	}

	rLoop := httptest.NewRequest("POST", prefix+"v2/open", nil)
	rLoop.RemoteAddr = "127.0.0.1:44321"
	rLoop.Header.Set("X-PiuLink-Peer", "198.51.100.1")
	if got := resolvePeerIP(rLoop); got != "198.51.100.1" {
		t.Fatalf("loopback proxy should honor valid X-PiuLink-Peer, got %q", got)
	}
}

func TestWebPageInjectsSRIAndSecurityHeaders(t *testing.T) {
	d := &directory{now: time.Now}
	w := httptest.NewRecorder()
	d.ServeHTTP(w, httptest.NewRequest("GET", prefix+"web", nil))
	if w.Code != http.StatusOK {
		t.Fatalf("GET /piulink/web returned %d", w.Code)
	}
	if w.Header().Get("X-Frame-Options") != "DENY" ||
		w.Header().Get("Cross-Origin-Opener-Policy") != "same-origin" ||
		w.Header().Get("Cross-Origin-Resource-Policy") != "same-origin" {
		t.Fatalf("missing security headers: %v", w.Header())
	}
	body := w.Body.String()
	if !strings.Contains(body, `integrity="sha384-`) || !strings.Contains(body, `crossorigin="anonymous"`) {
		t.Fatalf("expected SRI integrity attribute in web.html, got: %s", body)
	}
}
