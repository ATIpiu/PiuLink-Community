package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"net/http/httptest"
	"net/netip"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

const sample = `{"schema":1,"platform":"android","version":"0.3.193","events":[{"time":1770000000,"code":"crash.exception","symbol":"java.lang.RuntimeException"}]}`

func send(c *collector, method, route, media, body string) (int, string) {
	r := httptest.NewRequest(method, route, bytes.NewBufferString(body))
	r.Header.Set("X-PiuLink-Peer", "192.0.2.5")
	r.Header.Set("Content-Type", media)
	w := httptest.NewRecorder()
	c.ServeHTTP(w, r)
	return w.Code, w.Body.String()
}
func TestContract(t *testing.T) {
	for _, tc := range []struct {
		method, route, media, body string
		want                       int
	}{
		{"POST", path, "application/json", sample, 201},
		{"GET", path, "", "", 405}, {"POST", path + "?debug=1", "application/json", sample, 404},
		{"POST", path + "/id", "application/json", sample, 404}, {"POST", path, "multipart/form-data", sample, 415},
		{"POST", path, "application/json", sample + sample, 400},
		{"POST", path, "application/json", strings.Replace(sample, "java.lang.RuntimeException", "https://private", 1), 400},
		{"POST", path, "application/json", strings.Replace(sample, "\"symbol\":", "\"message\":", 1), 400},
		{"POST", path, "application/json", strings.Replace(sample, "crash.exception", "other.unknown", 1), 400},
		{"POST", path, "application/json", strings.Repeat(" ", maxBody) + sample, 413},
	} {
		c := &collector{dir: t.TempDir(), slots: make(chan struct{}, 1)}
		status, id := send(c, tc.method, tc.route, tc.media, tc.body)
		if status != tc.want {
			t.Fatalf("%s %s: %d want %d", tc.method, tc.route, status, tc.want)
		}
		all, _ := os.ReadDir(c.dir)
		var files []os.DirEntry
		for _, file := range all {
			if reportFile.MatchString(file.Name()) {
				files = append(files, file)
			}
		}
		if tc.want == 201 {
			if len(files) != 1 || !reportFile.MatchString(id+".json") || files[0].Name() != id+".json" {
				t.Fatal("receipt mismatch")
			}
			content, err := os.ReadFile(filepath.Join(c.dir, id+".json"))
			if err != nil || !bytes.Contains(content, []byte("java.lang.RuntimeException")) {
				t.Fatal("missing crash")
			}
		} else if len(files) != 0 {
			t.Fatal("rejected payload persisted")
		}
	}
}
func TestLimitsAndRetention(t *testing.T) {
	c := &collector{dir: t.TempDir(), slots: make(chan struct{}, 1)}
	now := time.Now()
	for i := 0; i < 7; i++ {
		ip := netip.MustParseAddr(fmt.Sprintf("2001:db8::%x", i+1))
		if c.admit(ip, now) != (i < 6) {
			t.Fatal("per-prefix quota")
		}
	}
	for i := 0; i < 115; i++ {
		ip := netip.AddrFrom4([4]byte{192, 0, 2, byte(i)})
		if c.admit(ip, now) != (i < 114) {
			t.Fatal("global quota")
		}
	}
	old := filepath.Join(c.dir, strings.Repeat("a", 20)+".json")
	if err := os.WriteFile(old, []byte(sample), 0600); err != nil {
		t.Fatal(err)
	}
	cutoff := now.Add(-retention - time.Minute)
	if err := os.Chtimes(old, cutoff, cutoff); err != nil {
		t.Fatal(err)
	}
	if err := c.prune(now); err != nil || c.stored != 0 {
		t.Fatal("prune")
	}
	if _, err := os.Stat(old); !os.IsNotExist(err) {
		t.Fatal("expired report remains")
	}
	c.stored = maxReports
	if _, err := c.save(report{}); err != errQuota {
		t.Fatal("disk quota")
	}
}

func TestSeverityAndNetworkEvidence(t *testing.T) {
	for _, tc := range []struct {
		fields string
		want   int
	}{
		{`"level":"error","reason":"timeout","port":47989,"elapsedMs":3001`, 201},
		{`"level":"warning","status":404`, 201},
		{`"level":"private detail"`, 400},
		{`"elapsedMs":-1`, 400}, {`"port":65536`, 400}, {`"status":99`, 400},
		{`"address":"192.0.2.1"`, 400},
	} {
		body := fmt.Sprintf(`{"schema":1,"platform":"windows-client","version":"0.2.41","events":[{"time":1770000000,"code":"connect.probe",%s}]}`, tc.fields)
		c := &collector{dir: t.TempDir(), slots: make(chan struct{}, 1)}
		if got, _ := send(c, "POST", path, "application/json", body); got != tc.want {
			t.Errorf("%s: got %d, want %d", tc.fields, got, tc.want)
		}
	}
}

func TestOptionalDescription(t *testing.T) {
	for _, tc := range []struct {
		field       string
		want        int
		description string
	}{
		{`"description":"  平板打开 P2P 邀请。\n提示打洞失败。  "`, 201, "平板打开 P2P 邀请。\n提示打洞失败。"},
		{`"description":" "`, 201, ""},
		{`"description":"` + strings.Repeat("字", maxDescription) + `"`, 201, strings.Repeat("字", maxDescription)},
		{`"description":"` + strings.Repeat("字", maxDescription+1) + `"`, 400, ""},
		{`"description":"text\u001b[31m"`, 400, ""},
		{`"description":{"problem":"invalid"}`, 400, ""},
	} {
		c := &collector{dir: t.TempDir(), slots: make(chan struct{}, 1)}
		body := strings.Replace(sample, "{", "{"+tc.field+",", 1)
		status, id := send(c, "POST", path, "application/json", body)
		if status != tc.want {
			t.Fatalf("description request returned %d, want %d", status, tc.want)
		}
		if status == 201 {
			raw, err := os.ReadFile(filepath.Join(c.dir, id+".json"))
			if err != nil {
				t.Fatal(err)
			}
			var stored report
			if err = json.Unmarshal(raw, &stored); err != nil || stored.Description != tc.description {
				t.Fatalf("description did not round trip (parse error: %v)", err)
			}
			if tc.description == "" && bytes.Contains(raw, []byte(`"description"`)) {
				t.Fatal("empty description should be omitted")
			}
		}
	}
}

func TestInvalidRequestDoesNotConsumeBudget(t *testing.T) {
	c := &collector{dir: t.TempDir(), slots: make(chan struct{}, 1)}
	status, _ := send(c, "POST", path, "application/json", `{"invalid":true}`)
	if status != 400 {
		t.Fatalf("invalid request returned %d, want 400", status)
	}
	budgetPath := filepath.Join(c.dir, ".upload-budget")
	if _, err := os.Stat(budgetPath); !os.IsNotExist(err) {
		t.Fatalf("invalid request must not write upload budget, stat err=%v", err)
	}
	status, _ = send(c, "POST", path, "application/json", sample)
	if status != 201 {
		t.Fatalf("valid request returned %d, want 201", status)
	}
	raw, err := os.ReadFile(budgetPath)
	if err != nil {
		t.Fatal(err)
	}
	var used usage
	if err = json.Unmarshal(raw, &used); err != nil || used.Today < 1024 {
		t.Fatalf("valid request did not record upload budget: %+v (%v)", used, err)
	}
}
