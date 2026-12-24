package main

import (
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

func TestWebInviteRolesAndExpiry(t *testing.T) {
	now := time.Now()
	d := directory{now: func() time.Time { return now }}
	landing := httptest.NewRecorder()
	d.ServeHTTP(landing, httptest.NewRequest("HEAD", prefix+"web", nil))
	if landing.Code != 200 || landing.Header().Get("X-PiuLink-Presentation") != "1" || landing.Body.Len() != 0 {
		t.Fatal("presentation capability must be visible without opening an invite")
	}
	owner := strings.Repeat("a", 64)
	sum := sha256.Sum256([]byte("piulink-web-room\n" + owner))
	room := hex.EncodeToString(sum[:])
	id := strings.Repeat("b", 64)
	desc := webDescription{"v=0\r\nm=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\na=fingerprint:sha-256 test\r\n", strings.Repeat("f", 64)}
	call := func(endpoint, key string, q webSignal, want int) webSignal {
		t.Helper()
		body, _ := json.Marshal(q)
		r := httptest.NewRequest("POST", prefix+"web/v1/"+endpoint, bytes.NewReader(body))
		r.Header.Set("Authorization", "Bearer "+key)
		w := httptest.NewRecorder()
		d.ServeHTTP(w, r)
		if w.Code != want {
			t.Fatalf("%s %s returned %d want %d", endpoint, q.Action, w.Code, want)
		}
		var s webSignal
		if w.Code == 200 {
			if err := json.Unmarshal(w.Body.Bytes(), &s); err != nil {
				t.Fatal(err)
			}
		}
		return s
	}
	offer := webSignal{"offer", id, desc}
	call("connect", room, offer, 404)
	call("host", owner, webSignal{Action: "poll"}, 200)
	call("connect", room, webSignal{"offer", id, webDescription{SDP: "media bytes"}}, 400)
	call("connect", room, offer, 200)
	call("connect", room, offer, 200)
	call("connect", room, webSignal{"offer", strings.Repeat("c", 64), desc}, 409)
	if got := call("host", owner, webSignal{Action: "poll"}, 200); got.Description != desc || got.ID != id {
		t.Fatal("lost offer")
	}
	call("host", room, webSignal{"answer", id, desc}, 404)
	call("host", owner, webSignal{"answer", id, desc}, 204)
	if got := call("connect", room, webSignal{Action: "poll", ID: id}, 200); got.Action != "answer" {
		t.Fatal("lost answer")
	}
	call("host", owner, webSignal{Action: "close"}, 204)
	call("connect", room, offer, 404)
	call("host", owner, webSignal{Action: "poll"}, 200)
	call("connect", room, offer, 200)
	call("host", owner, webSignal{Action: "reject", ID: id}, 204)
	if got := call("connect", room, webSignal{Action: "poll", ID: id}, 200); got.Action != "reject" {
		t.Fatal("missing rejection")
	}
	call("host", owner, webSignal{Action: "close"}, 204)
	call("host", owner, webSignal{Action: "poll"}, 200)
	call("connect", room, offer, 200)
	call("connect", room, webSignal{Action: "cancel", ID: strings.Repeat("c", 64)}, 409)
	call("connect", room, webSignal{Action: "cancel", ID: id}, 204)
	call("connect", room, webSignal{Action: "cancel", ID: id}, 204)
	if got := call("host", owner, webSignal{Action: "poll"}, 200); got.Action != "cancelled" || got.ID != id {
		t.Fatal("host did not observe the cancelled request")
	}
	call("host", owner, webSignal{"answer", id, desc}, 409)
	now = now.Add(100 * time.Second)
	call("connect", room, offer, 404)
}

func TestWebIceRequiresActiveSessionAndIgnoresUntrustedHost(t *testing.T) {
	now := time.Now()
	d := directory{now: func() time.Time { return now }}
	owner := strings.Repeat("a", 64)
	sum := sha256.Sum256([]byte("piulink-web-room\n" + owner))
	room := hex.EncodeToString(sum[:])

	// Unauthenticated request is rejected.
	req := httptest.NewRequest("GET", prefix+"web/v1/ice", nil)
	w := httptest.NewRecorder()
	d.ServeHTTP(w, req)
	if w.Code != 401 {
		t.Fatalf("unauthenticated web/v1/ice returned %d, want 401", w.Code)
	}

	// Non-existent room is rejected.
	req = httptest.NewRequest("GET", prefix+"web/v1/ice", nil)
	req.Header.Set("Authorization", "Bearer "+room)
	w = httptest.NewRecorder()
	d.ServeHTTP(w, req)
	if w.Code != 404 {
		t.Fatalf("unknown room web/v1/ice returned %d, want 404", w.Code)
	}

	// Open room via host poll.
	body, _ := json.Marshal(webSignal{Action: "poll"})
	hostReq := httptest.NewRequest("POST", prefix+"web/v1/host", bytes.NewReader(body))
	hostReq.Header.Set("Authorization", "Bearer "+owner)
	hostW := httptest.NewRecorder()
	d.ServeHTTP(hostW, hostReq)
	if hostW.Code != 200 {
		t.Fatalf("host poll returned %d, want 200", hostW.Code)
	}

	// Active room succeeds and does not reflect untrusted r.Host.
	req = httptest.NewRequest("GET", prefix+"web/v1/ice", nil)
	req.Host = "evil.attacker.invalid:9999"
	req.Header.Set("Authorization", "Bearer "+room)
	w = httptest.NewRecorder()
	d.ServeHTTP(w, req)
	if w.Code != 200 {
		t.Fatalf("active room web/v1/ice returned %d, want 200", w.Code)
	}
	if strings.Contains(w.Body.String(), "evil.attacker.invalid") {
		t.Fatalf("web/v1/ice reflected untrusted Host header: %s", w.Body.String())
	}
	if !strings.Contains(w.Body.String(), "stun:piulink.atipiu.org:3478") {
		t.Fatalf("web/v1/ice missing default STUN server: %s", w.Body.String())
	}
}
