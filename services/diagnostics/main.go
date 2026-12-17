package main

import (
	"crypto/rand"
	_ "embed"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"mime"
	"net"
	"net/http"
	"net/netip"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"sync"
	"time"
	"unicode"
	"unicode/utf8"
)

const path = "/piulink/v1/diagnostics"
const maxBody = 16 * 1024
const maxDescription = 500
const maxReports = 2048
const retention = 14 * 24 * time.Hour

//go:embed events.txt
var eventList string

func set(values string) map[string]bool {
	m := map[string]bool{}
	for _, value := range strings.Fields(values) {
		m[value] = true
	}
	return m
}

var libraries = set("ios_app libmoonlight_core.so libgojni.so libc.so libart.so libmediandk.so libstagefright.so")
var codes = set(eventList)
var platforms = set("android ios windows-host windows-client macos-client macos-host linux-host linux-client harmony-client piulink-support web")
var version = regexp.MustCompile(`^[0-9]{1,4}\.[0-9]{1,4}\.[0-9]{1,5}$`)
var symbol = regexp.MustCompile(`^[A-Za-z_$][A-Za-z0-9_.$]{0,158}$`)
var reportFile = regexp.MustCompile(`^[a-f0-9]{20}\.json$`)

var levels = set("debug info warning error")
var reasons = set("timeout dns refused tls unreachable rejected offline invalid protocol unknown")

func normalizePlatform(raw string) string {
	p := strings.ToLower(strings.TrimSpace(raw))
	if p == "harmony" || p == "harmonyos" {
		return "harmony-client"
	}
	return p
}

func normalizeVersion(raw string) string {
	v := strings.TrimSpace(raw)
	v = strings.TrimPrefix(v, "v")
	v = strings.TrimPrefix(v, "V")
	if idx := strings.IndexAny(v, "-+"); idx > 0 {
		v = v[:idx]
	}
	return v
}

func normalizeLevel(raw string) (string, bool) {
	switch strings.ToLower(strings.TrimSpace(raw)) {
	case "":
		return "", true
	case "debug", "dbg":
		return "debug", true
	case "info", "inf":
		return "info", true
	case "warn", "warning":
		return "warning", true
	case "err", "error", "fatal", "severe":
		return "error", true
	default:
		return "", false
	}
}

func allowsReason(code string) bool {
	return strings.HasPrefix(code, "connect.") ||
		code == "app.error" ||
		code == "web.error" ||
		strings.HasSuffix(code, "_failed") ||
		strings.HasSuffix(code, ".failed")
}

func allowsSymbol(code string) bool {
	return code == "crash.frame" ||
		code == "crash.exception" ||
		code == "app.error" ||
		strings.HasPrefix(code, "connect.") ||
		strings.HasSuffix(code, "_failed") ||
		strings.HasSuffix(code, ".failed")
}

func writeBadRequest(w http.ResponseWriter, reason string) {
	w.Header().Set("Content-Type", "text/plain; charset=utf-8")
	w.WriteHeader(http.StatusBadRequest)
	_, _ = fmt.Fprintf(w, "invalid_payload: %s", reason)
}

type event struct {
	Time      int64  `json:"time"`
	Code      string `json:"code"`
	Level     string `json:"level,omitempty"`
	Port      int    `json:"port,omitempty"`
	ElapsedMs *int   `json:"elapsedMs,omitempty"`
	Status    int    `json:"status,omitempty"`
	Reason    string `json:"reason,omitempty"`
	Symbol    string `json:"symbol,omitempty"`
	Value     *int   `json:"value,omitempty"`
	Build     string `json:"build,omitempty"`
}
type report struct {
	Schema      int     `json:"schema"`
	Platform    string  `json:"platform"`
	Version     string  `json:"version"`
	Description string  `json:"description,omitempty"`
	Events      []event `json:"events"`
}

func (r *report) normalizeAndValidate() (bool, string) {
	if r.Schema != 1 {
		return false, "schema must be 1"
	}
	r.Platform = normalizePlatform(r.Platform)
	if !platforms[r.Platform] {
		return false, "unsupported platform"
	}
	r.Version = normalizeVersion(r.Version)
	if !version.MatchString(r.Version) {
		return false, "invalid version"
	}
	if len(r.Events) < 1 || len(r.Events) > 96 {
		return false, "events count must be 1..96"
	}
	r.Description = strings.TrimSpace(r.Description)
	if utf8.RuneCountInString(r.Description) > maxDescription ||
		strings.ContainsFunc(r.Description, func(c rune) bool {
			return unicode.IsControl(c) && c != '\n' && c != '\t'
		}) {
		return false, "invalid description"
	}
	for i := range r.Events {
		e := &r.Events[i]
		if !codes[e.Code] {
			return false, "unknown event code"
		}
		if e.Time < 946684800 || e.Time > 4102444800 {
			return false, "invalid event timestamp"
		}
		if normLevel, ok := normalizeLevel(e.Level); !ok {
			return false, "invalid event level"
		} else {
			e.Level = normLevel
		}
		if e.Port < 0 || e.Port > 65535 {
			return false, "invalid event port"
		}
		if e.ElapsedMs != nil && (*e.ElapsedMs < 0 || *e.ElapsedMs > 86400000) {
			return false, "invalid event elapsedMs"
		}
		if e.Status != 0 && (e.Status < 100 || e.Status > 599) {
			return false, "invalid event status"
		}
		if e.Reason != "" {
			e.Reason = strings.ToLower(strings.TrimSpace(e.Reason))
			if !allowsReason(e.Code) || !reasons[e.Reason] {
				return false, "invalid event reason"
			}
		}
		connection := strings.HasPrefix(e.Code, "connect.")
		value := 0
		if e.Value != nil {
			value = *e.Value
		}
		if connection && (int64(value) < -2147483648 || int64(value) > 2147483647) {
			return false, "invalid connection value"
		}
		if !connection && (value < 0 || (value > 1000000 && e.Code != "crash.native_frame") || value > 2147483647) {
			return false, "invalid event value"
		}
		if e.Code == "crash.native_frame" {
			if !libraries[e.Symbol] {
				return false, "invalid native_frame library"
			}
		} else if e.Symbol != "" && (!allowsSymbol(e.Code) || !symbol.MatchString(e.Symbol)) {
			return false, "invalid event symbol"
		}
		if e.Build != "" {
			e.Build = normalizeVersion(e.Build)
			if !version.MatchString(e.Build) {
				return false, "invalid event build"
			}
		}
	}
	return true, ""
}

func (r report) valid() bool {
	copyRep := r
	if len(r.Events) > 0 {
		copyRep.Events = append([]event(nil), r.Events...)
	}
	ok, _ := copyRep.normalizeAndValidate()
	return ok
}

type collector struct {
	dir           string
	mu            sync.Mutex
	minute        int64
	total, stored int
	peers         map[netip.Prefix]int
	slots         chan struct{}
	readTokens    []string
}

func (c *collector) admit(ip netip.Addr, now time.Time) bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	minute := now.Unix() / 60
	if c.peers == nil || c.minute != minute {
		c.minute = minute
		c.total = 0
		c.peers = make(map[netip.Prefix]int)
	}
	ip = ip.Unmap()
	bits := 32
	if ip.Is6() {
		bits = 64
	}
	peer := netip.PrefixFrom(ip, bits).Masked()
	if c.total >= 120 || c.peers[peer] >= 6 {
		return false
	}
	c.peers[peer]++
	c.total++
	return true
}
func (c *collector) prune(now time.Time) error {
	c.mu.Lock()
	defer c.mu.Unlock()
	entries, err := os.ReadDir(c.dir)
	if err != nil {
		return err
	}
	count := 0
	for _, entry := range entries {
		if !reportFile.MatchString(entry.Name()) {
			continue
		}
		info, err := entry.Info()
		if err != nil {
			return err
		}
		if info.ModTime().Before(now.Add(-retention)) {
			if err := os.Remove(filepath.Join(c.dir, entry.Name())); err != nil {
				return err
			}
		} else {
			count++
		}
	}
	c.stored = count
	return nil
}

var errQuota = errors.New("report quota")

func (c *collector) save(r report) (string, error) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.stored >= maxReports {
		return "", errQuota
	}
	var nonce [10]byte
	if _, err := rand.Read(nonce[:]); err != nil {
		return "", err
	}
	id := hex.EncodeToString(nonce[:])
	name := filepath.Join(c.dir, id+".json")
	// A single private staging file is enough because saves are serialized.
	// A crash can leave only this bounded file, never a partial visible report.
	temp := filepath.Join(c.dir, ".pending")
	if err := os.Remove(temp); err != nil && !errors.Is(err, os.ErrNotExist) {
		return "", err
	}
	file, err := os.OpenFile(temp, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0600)
	if err != nil {
		return "", err
	}
	err = json.NewEncoder(file).Encode(r)
	if err == nil {
		err = file.Sync()
	}
	closeErr := file.Close()
	if err = errors.Join(err, closeErr); err != nil {
		os.Remove(temp)
		return "", err
	}
	// Link publishes the complete report without overwriting an existing ID.
	if err := os.Link(temp, name); err != nil {
		os.Remove(temp)
		return "", err
	}
	// Remove the temporary link before the next write so the report stays immutable.
	if err := os.Remove(temp); err != nil {
		return "", err
	}
	c.stored++
	return id, nil
}
type countingReader struct {
	r io.Reader
	n int64
}

func (cr *countingReader) Read(p []byte) (int, error) {
	n, err := cr.r.Read(p)
	cr.n += int64(n)
	return n, err
}

func (c *collector) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Cache-Control", "no-store")
	w.Header().Set("X-Content-Type-Options", "nosniff")
	if r.Method == http.MethodGet && (r.URL.Path == path || strings.HasPrefix(r.URL.Path, path+"/")) {
		c.handleRead(w, r)
		return
	}
	if r.URL.Path != path || r.URL.RawQuery != "" {
		w.WriteHeader(404)
		return
	}
	if r.Method != http.MethodPost {
		w.WriteHeader(405)
		return
	}
	// The private socket only admits Caddy, which overwrites this header.
	peer, err := netip.ParseAddr(r.Header.Get("X-PiuLink-Peer"))
	if err != nil {
		writeBadRequest(w, "missing peer header")
		return
	}
	if !c.admit(peer, time.Now()) {
		w.Header().Set("Retry-After", "60")
		w.WriteHeader(429)
		return
	}
	media, _, err := mime.ParseMediaType(r.Header.Get("Content-Type"))
	if err != nil || media != "application/json" || r.Header.Get("Content-Encoding") != "" {
		w.WriteHeader(415)
		return
	}
	if r.ContentLength > maxBody {
		w.WriteHeader(413)
		return
	}
	select {
	case c.slots <- struct{}{}:
		defer func() { <-c.slots }()
	default:
		w.WriteHeader(503)
		return
	}
	cr := &countingReader{r: http.MaxBytesReader(w, r.Body, maxBody)}
	dec := json.NewDecoder(cr)
	dec.DisallowUnknownFields()
	var data report
	if err = dec.Decode(&data); err == nil {
		var extra any
		if tail := dec.Decode(&extra); tail != io.EOF {
			if tail == nil {
				err = errors.New("trailing JSON")
			} else {
				err = tail
			}
		}
	}
	if err != nil {
		var limit *http.MaxBytesError
		if errors.As(err, &limit) {
			w.WriteHeader(413)
		} else {
			writeBadRequest(w, "malformed json")
		}
		return
	}
	if ok, reason := data.normalizeAndValidate(); !ok {
		writeBadRequest(w, reason)
		return
	}
	allowed, err := c.reserve(time.Now(), cr.n)
	if err != nil {
		w.WriteHeader(503)
		return
	}
	if !allowed {
		w.Header().Set("Retry-After", "86400")
		w.WriteHeader(429)
		return
	}
	id, err := c.save(data)
	if err != nil {
		w.WriteHeader(503)
		return
	}
	w.Header().Set("Content-Type", "text/plain; charset=utf-8")
	w.WriteHeader(201)
	fmt.Fprint(w, id)
}
func main() {
	if os.Getenv("LISTEN_FDS") != "1" || os.Getenv("LISTEN_PID") != fmt.Sprint(os.Getpid()) {
		log.Fatal("systemd socket required")
	}
	f := os.NewFile(3, "diagnostics.socket")
	listener, err := net.FileListener(f)
	if err != nil {
		log.Fatal(err)
	}
	f.Close()
	if listener.Addr().Network() != "unix" {
		log.Fatal("Unix socket required")
	}
	c := &collector{
		dir:        os.Getenv("STATE_DIRECTORY"),
		slots:      make(chan struct{}, 8),
		readTokens: loadReadTokensFromEnv(),
	}
	if err := c.prune(time.Now()); err != nil {
		log.Fatal(err)
	}
	go func() {
		for now := range time.Tick(time.Hour) {
			if err := c.prune(now); err != nil {
				log.Print("report cleanup failed")
			}
		}
	}()
	server := http.Server{Handler: c, ReadTimeout: 8 * time.Second, WriteTimeout: 12 * time.Second, IdleTimeout: 15 * time.Second, MaxHeaderBytes: 4096}
	log.Fatal(server.Serve(listener))
}
