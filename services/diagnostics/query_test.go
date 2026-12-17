package main

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

func TestCompatibilityFixes(t *testing.T) {
	cases := []struct {
		name string
		body string
		want int
	}{
		{
			name: "harmony-client accepted",
			body: `{"schema":1,"platform":"harmony-client","version":"0.1.25","events":[{"time":1770000000,"code":"connect.p2p","level":"error","reason":"timeout"}]}`,
			want: 201,
		},
		{
			name: "harmony alias normalized",
			body: `{"schema":1,"platform":"harmony","version":"v0.1.25-beta.1","events":[{"time":1770000000,"code":"app.start","level":"INFO"}]}`,
			want: 201,
		},
		{
			name: "windows-client app.error with reason and symbol",
			body: `{"schema":1,"platform":"windows-client","version":"0.2.318","events":[{"time":1770000000,"code":"app.error","level":"ERR","reason":"timeout","symbol":"player_exit_1"}]}`,
			want: 201,
		},
		{
			name: "windows-client connect.stream with player_exit symbol",
			body: `{"schema":1,"platform":"windows-client","version":"0.2.318","events":[{"time":1770000000,"code":"connect.stream","reason":"protocol","symbol":"player_exit_255"}]}`,
			want: 201,
		},
		{
			name: "piulink-support ticket accepted",
			body: `{"schema":1,"platform":"piulink-support","version":"1.0.0","description":"user reported black screen","events":[{"time":1770000000,"code":"support.ticket","level":"info"}]}`,
			want: 201,
		},
		{
			name: "unsafe symbol still rejected",
			body: `{"schema":1,"platform":"windows-client","version":"0.2.318","events":[{"time":1770000000,"code":"app.error","symbol":"https://secret.example"}]}`,
			want: 400,
		},
		{
			name: "reason on app.start still rejected",
			body: `{"schema":1,"platform":"windows-client","version":"0.2.318","events":[{"time":1770000000,"code":"app.start","reason":"timeout"}]}`,
			want: 400,
		},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			c := &collector{dir: t.TempDir(), slots: make(chan struct{}, 2)}
			got, respBody := send(c, http.MethodPost, path, "application/json", tc.body)
			if got != tc.want {
				t.Fatalf("got status %d (%q), want %d", got, respBody, tc.want)
			}
			if tc.want == 400 && !strings.HasPrefix(respBody, "invalid_payload:") {
				t.Fatalf("expected structured 400 reason, got %q", respBody)
			}
		})
	}
}

func TestReadQueryAPI(t *testing.T) {
	dir := t.TempDir()
	token := "test-read-token-0123456789abcdef"
	c := &collector{
		dir:        dir,
		slots:      make(chan struct{}, 4),
		readTokens: []string{token},
	}

	pcPayload := `{"schema":1,"platform":"windows-host","version":"0.2.318","description":"black screen [env: Win11]","events":[{"time":1770000001,"code":"app.start"},{"time":1770000002,"code":"connect.p2p","reason":"timeout","elapsedMs":5000},{"time":1770000003,"code":"display.prepare_failed"}]}`
	phonePayload := `{"schema":1,"platform":"android","version":"0.3.399","description":"phone stuck [env: Android 15]","events":[{"time":1770000001,"code":"diag.start"},{"time":1770000004,"code":"stream.android.video_stalled","value":1}]}`

	st1, pcID := send(c, http.MethodPost, path, "application/json", pcPayload)
	if st1 != 201 {
		t.Fatalf("upload pc failed: %d", st1)
	}
	st2, phoneID := send(c, http.MethodPost, path, "application/json", phonePayload)
	if st2 != 201 {
		t.Fatalf("upload phone failed: %d", st2)
	}

	doGet := func(target, auth string) *httptest.ResponseRecorder {
		r := httptest.NewRequest(http.MethodGet, target, nil)
		if auth != "" {
			r.Header.Set("Authorization", auth)
		}
		w := httptest.NewRecorder()
		c.ServeHTTP(w, r)
		return w
	}

	// Unauthorized
	if w := doGet(path+"/"+pcID, ""); w.Code != 401 {
		t.Fatalf("missing auth: got %d want 401", w.Code)
	}
	if w := doGet(path+"/"+pcID, "Bearer wrong-token"); w.Code != 401 {
		t.Fatalf("wrong auth: got %d want 401", w.Code)
	}

	// Single receipt with priority_only=1 (filters out app.start info event)
	w := doGet(path+"/"+pcID+"?priority_only=1", "Bearer "+token)
	if w.Code != 200 {
		t.Fatalf("single query: got %d (%s)", w.Code, w.Body.String())
	}
	var single queryReport
	if err := json.Unmarshal(w.Body.Bytes(), &single); err != nil {
		t.Fatalf("decode single: %v", err)
	}
	if single.Receipt != pcID || single.Platform != "windows-host" {
		t.Fatalf("unexpected metadata: %+v", single)
	}
	if single.Summary.TotalEvents != 3 || single.Summary.ErrorCount != 2 || !single.Summary.HasConnectionFailure {
		t.Fatalf("unexpected summary: %+v", single.Summary)
	}
	if len(single.Events) != 2 {
		t.Fatalf("priority_only should keep 2 error events, got %d: %+v", len(single.Events), single.Events)
	}

	// Batch multi-device lookup (PC + Phone + missing)
	missingID := "deadbeef000000000000"
	w = doGet(path+"?receipts="+pcID+","+phoneID+","+missingID+"&min_level=warning", "Bearer "+token)
	if w.Code != 200 {
		t.Fatalf("batch query: got %d (%s)", w.Code, w.Body.String())
	}
	var batch queryBatchResponse
	if err := json.Unmarshal(w.Body.Bytes(), &batch); err != nil {
		t.Fatalf("decode batch: %v", err)
	}
	if len(batch.Reports) != 2 || len(batch.Missing) != 1 || batch.Missing[0] != missingID {
		t.Fatalf("unexpected batch result: reports=%d missing=%v", len(batch.Reports), batch.Missing)
	}
	if batch.Reports[1].Summary.WarningCount != 1 || len(batch.Reports[1].Events) != 1 {
		t.Fatalf("phone report warning filter failed: %+v", batch.Reports[1])
	}

	// List recent filtered by platform
	w = doGet(path+"?platform=android&limit=5", "Bearer "+token)
	if w.Code != 200 {
		t.Fatalf("list query: got %d (%s)", w.Code, w.Body.String())
	}
	var listed queryBatchResponse
	if err := json.Unmarshal(w.Body.Bytes(), &listed); err != nil {
		t.Fatalf("decode list: %v", err)
	}
	if len(listed.Reports) != 1 || listed.Reports[0].Receipt != phoneID {
		t.Fatalf("unexpected platform list: %+v", listed.Reports)
	}
}
