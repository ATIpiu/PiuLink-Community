package main

import (
	"crypto/subtle"
	"encoding/json"
	"net/http"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"time"
)

var receiptRe = regexp.MustCompile(`^[a-f0-9]{20}$`)

var levelRank = map[string]int{
	"debug":   0,
	"info":    1,
	"warning": 2,
	"error":   3,
}

type reportSummary struct {
	TotalEvents          int    `json:"totalEvents"`
	ErrorCount           int    `json:"errorCount"`
	WarningCount         int    `json:"warningCount"`
	HasCrash             bool   `json:"hasCrash"`
	HasConnectionFailure bool   `json:"hasConnectionFailure"`
	HighestLevel         string `json:"highestLevel"`
}

type queryReport struct {
	Receipt     string        `json:"receipt"`
	ReceivedAt  string        `json:"receivedAt"`
	Schema      int           `json:"schema"`
	Platform    string        `json:"platform"`
	Version     string        `json:"version"`
	Description string        `json:"description,omitempty"`
	Summary     reportSummary `json:"summary"`
	Events      []event       `json:"events"`
}

type queryBatchResponse struct {
	Reports []queryReport `json:"reports"`
	Missing []string      `json:"missing,omitempty"`
}

func loadReadTokensFromEnv() []string {
	var raw []string
	if env := strings.TrimSpace(os.Getenv("PIULINK_DIAGNOSTICS_READ_TOKEN")); env != "" {
		raw = append(raw, env)
	}
	if filePath := strings.TrimSpace(os.Getenv("PIULINK_DIAGNOSTICS_READ_TOKEN_FILE")); filePath != "" {
		if data, err := os.ReadFile(filePath); err == nil {
			raw = append(raw, string(data))
		}
	}
	var tokens []string
	seen := map[string]bool{}
	for _, block := range raw {
		for _, part := range strings.FieldsFunc(block, func(r rune) bool {
			return r == ',' || r == '\n' || r == '\r'
		}) {
			tok := strings.TrimSpace(part)
			if tok != "" && !seen[tok] {
				seen[tok] = true
				tokens = append(tokens, tok)
			}
		}
	}
	return tokens
}

func (c *collector) readEnabled() bool {
	return len(c.readTokens) > 0
}

func (c *collector) authorizeRead(r *http.Request) bool {
	if !c.readEnabled() {
		return false
	}
	bearer, ok := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
	if !ok || bearer == "" {
		return false
	}
	for _, token := range c.readTokens {
		if len(bearer) == len(token) && subtle.ConstantTimeCompare([]byte(bearer), []byte(token)) == 1 {
			return true
		}
	}
	return false
}

func inferEventLevel(e event) string {
	if e.Level != "" {
		if _, ok := levelRank[e.Level]; ok {
			return e.Level
		}
	}
	code := e.Code
	if code == "legacy.warning" || code == "stream.android.video_stalled" ||
		strings.HasSuffix(code, "cleanup_failed") || strings.HasSuffix(code, "notification_failed") {
		return "warning"
	}
	if strings.HasPrefix(code, "connect.") || strings.HasPrefix(code, "crash.") || strings.HasPrefix(code, "exit.") ||
		strings.HasSuffix(code, ".error") || strings.HasSuffix(code, "_failed") || strings.HasSuffix(code, "_unhandled") ||
		code == "legacy.severe" || code == "transfer.host.failed" {
		return "error"
	}
	if code == "legacy.debug" {
		return "debug"
	}
	return "info"
}

func buildQueryReport(receipt string, modTime time.Time, r report, minLevel string, priorityOnly bool) queryReport {
	minRank := 0
	if minLevel != "" {
		if rank, ok := levelRank[minLevel]; ok {
			minRank = rank
		}
	}
	if priorityOnly && minRank < levelRank["warning"] {
		minRank = levelRank["warning"]
	}

	summary := reportSummary{
		TotalEvents:  len(r.Events),
		HighestLevel: "debug",
	}
	highestRank := -1
	filtered := make([]event, 0, len(r.Events))
	for _, e := range r.Events {
		lvl := inferEventLevel(e)
		e.Level = lvl
		rank := levelRank[lvl]
		if rank > highestRank {
			highestRank = rank
			summary.HighestLevel = lvl
		}
		switch lvl {
		case "error":
			summary.ErrorCount++
		case "warning":
			summary.WarningCount++
		}
		if strings.HasPrefix(e.Code, "crash.") || strings.HasPrefix(e.Code, "exit.") {
			summary.HasCrash = true
		}
		if strings.HasPrefix(e.Code, "connect.") {
			summary.HasConnectionFailure = true
		}
		if rank >= minRank {
			filtered = append(filtered, e)
		}
	}
	if highestRank < 0 {
		summary.HighestLevel = "info"
	}

	return queryReport{
		Receipt:     receipt,
		ReceivedAt:  modTime.UTC().Format(time.RFC3339),
		Schema:      r.Schema,
		Platform:    r.Platform,
		Version:     r.Version,
		Description: r.Description,
		Summary:     summary,
		Events:      filtered,
	}
}

func (c *collector) loadReport(receipt string) (report, time.Time, bool) {
	if !receiptRe.MatchString(receipt) {
		return report{}, time.Time{}, false
	}
	full := filepath.Join(c.dir, receipt+".json")
	info, err := os.Stat(full)
	if err != nil || !info.Mode().IsRegular() {
		return report{}, time.Time{}, false
	}
	data, err := os.ReadFile(full)
	if err != nil {
		return report{}, time.Time{}, false
	}
	var rep report
	if err := json.Unmarshal(data, &rep); err != nil {
		return report{}, time.Time{}, false
	}
	return rep, info.ModTime(), true
}

func parseMinLevel(raw string) (string, bool) {
	if raw == "" {
		return "", true
	}
	norm, ok := normalizeLevel(raw)
	return norm, ok
}

func (c *collector) handleRead(w http.ResponseWriter, r *http.Request) {
	if !c.readEnabled() {
		if r.URL.Path == path {
			w.WriteHeader(http.StatusMethodNotAllowed)
		} else {
			w.WriteHeader(http.StatusNotFound)
		}
		return
	}
	if !c.authorizeRead(r) {
		w.Header().Set("WWW-Authenticate", `Bearer realm="piulink-diagnostics"`)
		w.WriteHeader(http.StatusUnauthorized)
		return
	}

	q := r.URL.Query()
	minLevel, ok := parseMinLevel(strings.TrimSpace(q.Get("min_level")))
	if !ok {
		writeBadRequest(w, "invalid min_level")
		return
	}
	priorityOnly := q.Get("priority_only") == "1" || strings.EqualFold(q.Get("priority_only"), "true")

	// Single receipt lookup: GET /piulink/v1/diagnostics/{receipt}
	if strings.HasPrefix(r.URL.Path, path+"/") {
		receipt := strings.TrimPrefix(r.URL.Path, path+"/")
		if !receiptRe.MatchString(receipt) {
			writeBadRequest(w, "invalid receipt")
			return
		}
		rep, modTime, found := c.loadReport(receipt)
		if !found {
			w.WriteHeader(http.StatusNotFound)
			return
		}
		w.Header().Set("Content-Type", "application/json; charset=utf-8")
		w.WriteHeader(http.StatusOK)
		_ = json.NewEncoder(w).Encode(buildQueryReport(receipt, modTime, rep, minLevel, priorityOnly))
		return
	}

	// Batch lookup: GET /piulink/v1/diagnostics?receipts=id1,id2,...
	if rawReceipts := strings.TrimSpace(q.Get("receipts")); rawReceipts != "" {
		parts := strings.Split(rawReceipts, ",")
		if len(parts) > 8 {
			writeBadRequest(w, "too many receipts (max 8)")
			return
		}
		resp := queryBatchResponse{
			Reports: make([]queryReport, 0, len(parts)),
		}
		seen := map[string]bool{}
		for _, part := range parts {
			id := strings.TrimSpace(part)
			if id == "" {
				continue
			}
			if !receiptRe.MatchString(id) {
				writeBadRequest(w, "invalid receipt in receipts list")
				return
			}
			if seen[id] {
				continue
			}
			seen[id] = true
			rep, modTime, found := c.loadReport(id)
			if !found {
				resp.Missing = append(resp.Missing, id)
				continue
			}
			resp.Reports = append(resp.Reports, buildQueryReport(id, modTime, rep, minLevel, priorityOnly))
		}
		w.Header().Set("Content-Type", "application/json; charset=utf-8")
		w.WriteHeader(http.StatusOK)
		_ = json.NewEncoder(w).Encode(resp)
		return
	}

	// Recent list mode: GET /piulink/v1/diagnostics?platform=...&since=...&limit=...
	platformFilter := normalizePlatform(strings.TrimSpace(q.Get("platform")))
	if q.Get("platform") != "" && !platforms[platformFilter] {
		writeBadRequest(w, "invalid platform")
		return
	}
	var sinceUnix int64
	if rawSince := strings.TrimSpace(q.Get("since")); rawSince != "" {
		val, err := strconv.ParseInt(rawSince, 10, 64)
		if err != nil || val < 0 {
			writeBadRequest(w, "invalid since")
			return
		}
		sinceUnix = val
	}
	limit := 10
	if rawLimit := strings.TrimSpace(q.Get("limit")); rawLimit != "" {
		val, err := strconv.Atoi(rawLimit)
		if err != nil || val < 1 || val > 20 {
			writeBadRequest(w, "invalid limit (1..20)")
			return
		}
		limit = val
	}

	entries, err := os.ReadDir(c.dir)
	if err != nil {
		w.WriteHeader(http.StatusInternalServerError)
		return
	}
	type fileMeta struct {
		receipt string
		modTime time.Time
	}
	var files []fileMeta
	for _, entry := range entries {
		name := entry.Name()
		if !reportFile.MatchString(name) {
			continue
		}
		info, err := entry.Info()
		if err != nil || !info.Mode().IsRegular() {
			continue
		}
		if sinceUnix > 0 && info.ModTime().Unix() < sinceUnix {
			continue
		}
		files = append(files, fileMeta{
			receipt: strings.TrimSuffix(name, ".json"),
			modTime: info.ModTime(),
		})
	}
	sort.Slice(files, func(i, j int) bool {
		return files[i].modTime.After(files[j].modTime)
	})

	resp := queryBatchResponse{
		Reports: make([]queryReport, 0, limit),
	}
	for _, f := range files {
		if len(resp.Reports) >= limit {
			break
		}
		rep, modTime, found := c.loadReport(f.receipt)
		if !found {
			continue
		}
		if platformFilter != "" && rep.Platform != platformFilter {
			continue
		}
		qr := buildQueryReport(f.receipt, modTime, rep, minLevel, priorityOnly)
		if (minLevel != "" || priorityOnly) && len(qr.Events) == 0 {
			continue
		}
		resp.Reports = append(resp.Reports, qr)
	}

	w.Header().Set("Content-Type", "application/json; charset=utf-8")
	w.WriteHeader(http.StatusOK)
	_ = json.NewEncoder(w).Encode(resp)
}
