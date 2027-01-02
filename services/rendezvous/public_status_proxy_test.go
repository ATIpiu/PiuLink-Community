package main

import (
	"encoding/base64"
	"encoding/json"
	"fmt"
	"maps"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"strings"
	"testing"
	"time"
)

func TestPublicStatusRoutesExposeTheSameEndpointsAsStandalone(t *testing.T) {
	paths := func(filename string) map[string]bool {
		t.Helper()
		source, err := os.ReadFile(filename)
		if err != nil {
			t.Fatal(err)
		}
		result := make(map[string]bool)
		for _, line := range strings.Split(string(source), "\n") {
			fields := strings.Fields(line)
			if len(fields) < 3 || !strings.HasPrefix(fields[0], "@piulink_") || fields[1] != "path" {
				continue
			}
			for _, path := range fields[2:] {
				result[path] = true
			}
		}
		return result
	}
	standalone, proxy := paths("routes.caddy"), paths("routes-with-public-status.caddy")
	if !standalone[prefix+"v3/signal"] || !standalone[prefix+"v3/poll"] || !standalone[prefix+"web/v1/ice"] || !maps.Equal(standalone, proxy) {
		t.Fatalf("standalone and public-status templates must expose all signaling routes")
	}
}

func TestPublicStatusProxyPreservesLegacyRegistration(t *testing.T) {
	owner := strings.Repeat("a", 64)
	hostID := "00000000-0000-4000-8000-000000000001"
	room := roomKey(owner, hostID)
	now := time.Now()
	tlsSrv := httptest.NewTLSServer(nil)
	defer tlsSrv.Close()
	accept, cert := true, base64.StdEncoding.EncodeToString(tlsSrv.Certificate().Raw)
	upstream := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == prefix+"v2/host" {
			if !accept {
				w.WriteHeader(http.StatusNotFound)
				return
			}
			now = now.Add(25 * time.Second)
			w.WriteHeader(http.StatusNoContent)
			return
		}
		sendJSON(w, map[string]string{"cert": cert})
	}))
	defer upstream.Close()
	address, _ := url.Parse(upstream.URL)
	proxy := publicStatusProxy(address, func() time.Time { return now })
	poll := func(status string, expected int) {
		t.Helper()
		body, _ := json.Marshal(map[string]string{"hostId": hostID, "cert": cert})
		r := httptest.NewRequest("POST", prefix+"v2/host", strings.NewReader(string(body)))
		r.RemoteAddr = "127.0.0.1:12345"
		r.Header.Set("Authorization", "Bearer "+owner)
		r.Header.Set("X-PiuLink-Public-Direct", status)
		w := httptest.NewRecorder()
		proxy.ServeHTTP(w, r)
		if w.Code != expected {
			t.Fatalf("heartbeat returned %d, want %d", w.Code, expected)
		}
	}
	check := func(expected string) {
		t.Helper()
		r := httptest.NewRequest("POST", prefix+"v2/identity", nil)
		r.Header.Set("Authorization", "Bearer "+room)
		w := httptest.NewRecorder()
		proxy.ServeHTTP(w, r)
		var result map[string]string
		if w.Code != 200 || json.Unmarshal(w.Body.Bytes(), &result) != nil ||
			result["cert"] != cert || result["publicDirect"] != expected {
			t.Fatalf("unexpected identity status: %q", w.Body.String())
		}
	}
	poll("enabled", 204)
	check("enabled")
	accept = false
	poll("disabled", 404)
	check("enabled")
	accept = true
	poll("disabled", 204)
	check("disabled")
	poll("", 204)
	check("")
	poll("enabled", 204)
	now = now.Add(26 * time.Second)
	check("enabled")
	now = now.Add(10 * time.Second)
	check("")

	// Invalid certificates must not populate proxy publicDirect state.
	badBody, _ := json.Marshal(map[string]string{"hostId": hostID, "cert": "not-a-valid-x509"})
	badReq := httptest.NewRequest("POST", prefix+"v2/host", strings.NewReader(string(badBody)))
	badReq.RemoteAddr = "127.0.0.1:12345"
	badReq.Header.Set("Authorization", "Bearer "+owner)
	badReq.Header.Set("X-PiuLink-Public-Direct", "enabled")
	badW := httptest.NewRecorder()
	proxy.ServeHTTP(badW, badReq)
	check("")
}

func TestPublicStatusProxyCapsEmptyPeer(t *testing.T) {
	now := time.Now()
	tlsSrv := httptest.NewTLSServer(nil)
	defer tlsSrv.Close()
	cert := base64.StdEncoding.EncodeToString(tlsSrv.Certificate().Raw)
	upstream := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == prefix+"v2/host" {
			w.WriteHeader(http.StatusNoContent)
			return
		}
		sendJSON(w, map[string]string{"cert": cert})
	}))
	defer upstream.Close()
	address, _ := url.Parse(upstream.URL)
	proxy := publicStatusProxy(address, func() time.Time { return now })

	hostID := "00000000-0000-4000-8000-000000000001"
	makeOwner := func(i int) string {
		const hexDigits = "0123456789abcdef"
		b := []byte(strings.Repeat("0", 64))
		b[62] = hexDigits[(i>>4)&0xf]
		b[63] = hexDigits[i&0xf]
		return string(b)
	}

	// Register maxStatusProxyHostsPerIP + 1 hosts with empty RemoteAddr (peer == "").
	for i := 0; i <= maxStatusProxyHostsPerIP; i++ {
		owner := makeOwner(i)
		body, _ := json.Marshal(map[string]string{"hostId": hostID, "cert": cert})
		r := httptest.NewRequest("POST", prefix+"v2/host", strings.NewReader(string(body)))
		r.RemoteAddr = ""
		r.Header.Set("Authorization", "Bearer "+owner)
		r.Header.Set("X-PiuLink-Public-Direct", "enabled")
		w := httptest.NewRecorder()
		proxy.ServeHTTP(w, r)
		if w.Code != http.StatusNoContent {
			t.Fatalf("host %d returned %d", i, w.Code)
		}
	}

	// The (maxStatusProxyHostsPerIP + 1)-th entry must have been capped and not stored.
	overflowRoom := roomKey(makeOwner(maxStatusProxyHostsPerIP), hostID)
	r := httptest.NewRequest("POST", prefix+"v2/identity", nil)
	r.Header.Set("Authorization", "Bearer "+overflowRoom)
	w := httptest.NewRecorder()
	proxy.ServeHTTP(w, r)
	var result map[string]string
	if w.Code != 200 || json.Unmarshal(w.Body.Bytes(), &result) != nil {
		t.Fatalf("unexpected identity response: %d %q", w.Code, w.Body.String())
	}
	if result["publicDirect"] != "" {
		t.Fatalf("empty peer bypassed per-IP cap: got publicDirect=%q, want empty", result["publicDirect"])
	}
}

func TestPublicStatusProxyAggregatesIPv6Slash64Quota(t *testing.T) {
	now := time.Now()
	tlsSrv := httptest.NewTLSServer(nil)
	defer tlsSrv.Close()
	cert := base64.StdEncoding.EncodeToString(tlsSrv.Certificate().Raw)
	upstream := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == prefix+"v2/host" {
			w.WriteHeader(http.StatusNoContent)
			return
		}
		sendJSON(w, map[string]string{"cert": cert})
	}))
	defer upstream.Close()
	address, _ := url.Parse(upstream.URL)
	proxy := publicStatusProxy(address, func() time.Time { return now })

	hostID := "00000000-0000-4000-8000-000000000001"
	for i := 0; i <= maxStatusProxyHostsPerIP; i++ {
		owner := fmt.Sprintf("%064x", i+1)
		body, _ := json.Marshal(map[string]string{"hostId": hostID, "cert": cert})
		r := httptest.NewRequest("POST", prefix+"v2/host", strings.NewReader(string(body)))
		r.RemoteAddr = fmt.Sprintf("[2001:db8:9999:1111::%x]:54321", i+1)
		r.Header.Set("Authorization", "Bearer "+owner)
		r.Header.Set("X-PiuLink-Public-Direct", "enabled")
		w := httptest.NewRecorder()
		proxy.ServeHTTP(w, r)
		if w.Code != http.StatusNoContent {
			t.Fatalf("host %d returned %d", i, w.Code)
		}
	}

	overflowRoom := roomKey(fmt.Sprintf("%064x", maxStatusProxyHostsPerIP+1), hostID)
	r := httptest.NewRequest("POST", prefix+"v2/identity", nil)
	r.Header.Set("Authorization", "Bearer "+overflowRoom)
	w := httptest.NewRecorder()
	proxy.ServeHTTP(w, r)
	var result map[string]string
	if w.Code != 200 || json.Unmarshal(w.Body.Bytes(), &result) != nil {
		t.Fatalf("unexpected identity response: %d %q", w.Code, w.Body.String())
	}
	if result["publicDirect"] != "" {
		t.Fatalf("IPv6 /64 rotation bypassed per-subnet cap: got publicDirect=%q, want empty", result["publicDirect"])
	}
}
