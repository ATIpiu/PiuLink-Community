// Invitation directory, bounded ICE signaling and a STUN Binding responder.
package main

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"log"
	"net"
	"net/http"
	"net/netip"
	"os"
	"os/signal"
	"regexp"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"time"
	"unicode"
)

var extraStunServers = parseExtraStun(os.Getenv("PIULINK_EXTRA_STUN"))
var trustedProxies = parseTrustedProxies(os.Getenv("PIULINK_TRUSTED_PROXIES"))

func parseTrustedProxies(raw string) []netip.Prefix {
	var out []netip.Prefix
	for _, part := range strings.Split(raw, ",") {
		item := strings.TrimSpace(part)
		if item == "" {
			continue
		}
		if pfx, err := netip.ParsePrefix(item); err == nil {
			out = append(out, pfx)
			continue
		}
		if addr, err := netip.ParseAddr(item); err == nil {
			addr = addr.Unmap()
			out = append(out, netip.PrefixFrom(addr, addr.BitLen()))
		}
	}
	return out
}

func isTrustedProxyAddr(addr netip.Addr) bool {
	addr = addr.Unmap()
	if addr.IsLoopback() {
		return true
	}
	for _, pfx := range trustedProxies {
		if pfx.Contains(addr) {
			return true
		}
	}
	return false
}

// resolvePeerIP returns the peer IP derived from r.RemoteAddr, honoring
// X-PiuLink-Peer only when the immediate TCP peer is loopback or an explicitly
// configured trusted reverse proxy (PIULINK_TRUSTED_PROXIES).
func resolvePeerIP(r *http.Request) string {
	var remoteAddr netip.Addr
	hasRemote := false
	rawRemote := strings.TrimSpace(r.RemoteAddr)
	if rawRemote != "" {
		host := rawRemote
		if h, _, err := net.SplitHostPort(rawRemote); err == nil {
			host = h
		}
		if addr, err := netip.ParseAddr(host); err == nil {
			remoteAddr = addr.Unmap()
			hasRemote = true
		}
	}
	if hasRemote && isTrustedProxyAddr(remoteAddr) {
		if rawHdr := strings.TrimSpace(r.Header.Get("X-PiuLink-Peer")); rawHdr != "" {
			if addr, err := netip.ParseAddr(rawHdr); err == nil && addr.Zone() == "" {
				return addr.Unmap().String()
			}
		}
	}
	if hasRemote {
		return remoteAddr.String()
	}
	return ""
}

func parseExtraStun(raw string) []string {
	out := []string{}
	seen := map[string]bool{}
	for _, part := range strings.Split(raw, ",") {
		item := strings.TrimSpace(part)
		if item == "" || seen[item] {
			continue
		}
		host, portStr, err := net.SplitHostPort(item)
		if err != nil || host == "" {
			continue
		}
		port, err := strconv.Atoi(portStr)
		if err != nil || port < 1 || port > 65535 {
			continue
		}
		seen[item] = true
		out = append(out, item)
		if len(out) >= 4 {
			break
		}
	}
	return out
}

func stunAltPort() int {
	raw := strings.TrimSpace(os.Getenv("PIULINK_STUN_ALT_PORT"))
	if raw == "" {
		return 3479
	}
	port, err := strconv.Atoi(raw)
	if err != nil || port < 0 || port > 65535 {
		return 3479
	}
	return port
}

const prefix = "/piulink/"
const lease = 300 * time.Second
const maxRooms = 4096

var credential = regexp.MustCompile("^[0-9a-f]{64}$")
var uuid = regexp.MustCompile("^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$")
var remoteCodePattern = regexp.MustCompile("^[1-9][0-9]{8}$")
var hostKeyPattern = regexp.MustCompile("^[0-9A-F]{64}$")

func isValidLanHints(s string) bool {
	if len(s) > 192 {
		return false
	}
	for i := 0; i < len(s); i++ {
		if s[i] < 0x21 || s[i] > 0x7e {
			return false
		}
	}
	return true
}

type presence struct {
	HostID    string   `json:"hostId"`
	Addresses []string `json:"addresses"`
}
type publishRequest struct {
	HostID     string   `json:"hostId"`
	Addresses  []string `json:"addresses"`
	RemoteCode string   `json:"remoteCode,omitempty"`
	HostKey    string   `json:"hostKey,omitempty"`
	LanHints   string   `json:"lanHints,omitempty"`
}
type codeEntry struct {
	room      string
	hostID    string
	hostKey   string
	addresses []string
	lanHints  string
	until     time.Time
	peer      string
}
type entry struct {
	presence
	until time.Time
	peer  string
}
type directory struct {
	sync.Mutex
	rooms                    map[string]entry
	codes                    map[string]codeEntry
	now                      func() time.Time
	webRooms                 map[string]*webRoom
	resolveLimiter           *ipRateLimiter
	codeResolveLimiter       *ipRateLimiter
	codeResolveGlobalLimiter *ipRateLimiter
	webHostLimiter           *ipRateLimiter
	webIceLimiter            *ipRateLimiter
}

func (d *directory) resolveRateLimiter() *ipRateLimiter {
	d.Lock()
	defer d.Unlock()
	if d.resolveLimiter == nil {
		d.resolveLimiter = newIPRateLimiter(60, time.Minute, 4096)
	}
	return d.resolveLimiter
}

func (d *directory) codeResolveRateLimiter() *ipRateLimiter {
	d.Lock()
	defer d.Unlock()
	if d.codeResolveLimiter == nil {
		d.codeResolveLimiter = newIPRateLimiter(20, time.Minute, 4096)
	}
	return d.codeResolveLimiter
}

func (d *directory) codeResolveGlobalRateLimiter() *ipRateLimiter {
	d.Lock()
	defer d.Unlock()
	if d.codeResolveGlobalLimiter == nil {
		d.codeResolveGlobalLimiter = newIPRateLimiter(300, time.Minute, 1)
	}
	return d.codeResolveGlobalLimiter
}

func (d *directory) webHostRateLimiterLocked() *ipRateLimiter {
	if d.webHostLimiter == nil {
		d.webHostLimiter = newIPRateLimiter(24, time.Minute, 4096)
	}
	return d.webHostLimiter
}

func (d *directory) webIceRateLimiter() *ipRateLimiter {
	d.Lock()
	defer d.Unlock()
	if d.webIceLimiter == nil {
		d.webIceLimiter = newIPRateLimiter(30, time.Minute, 4096)
	}
	return d.webIceLimiter
}

func (d *directory) pruneExpired(now time.Time) {
	d.Lock()
	for k, v := range d.rooms {
		if !now.Before(v.until) {
			delete(d.rooms, k)
		}
	}
	for k, v := range d.codes {
		if !now.Before(v.until) {
			delete(d.codes, k)
		}
	}
	for k, v := range d.webRooms {
		if !now.Before(v.until) {
			delete(d.webRooms, k)
		}
	}
	onlineHosts := len(d.rooms)
	limiter := d.resolveLimiter
	codeResolveLimiter := d.codeResolveLimiter
	codeResolveGlobalLimiter := d.codeResolveGlobalLimiter
	webHostLimiter := d.webHostLimiter
	webIceLimiter := d.webIceLimiter
	d.Unlock()
	defaultUsageStats.RecordOnlineHosts(onlineHosts, now)
	defaultUsageStats.MaybeFlush(now)
	if limiter != nil {
		limiter.prune(now)
	}
	if codeResolveLimiter != nil {
		codeResolveLimiter.prune(now)
	}
	if codeResolveGlobalLimiter != nil {
		codeResolveGlobalLimiter.prune(now)
	}
	if webHostLimiter != nil {
		webHostLimiter.prune(now)
	}
	if webIceLimiter != nil {
		webIceLimiter.prune(now)
	}
}

func roomKey(owner, hostID string) string {
	sum := sha256.Sum256([]byte(owner + "\n" + hostID))
	return hex.EncodeToString(sum[:])
}

func candidate(value string) (string, bool) {
	ip, err := netip.ParseAddr(value)
	if err != nil || ip.Zone() != "" {
		return "", false
	}
	ip = ip.Unmap()
	return ip.String(), ip.IsGlobalUnicast() && !(ip.Is4() && ip.As4()[0] == 0)
}

func (d *directory) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Cache-Control", "no-store")
	w.Header().Set("Referrer-Policy", "no-referrer")
	if d.serveWeb(w, r) {
		return
	}
	if r.Method == "GET" && r.URL.Path == prefix+"join" {
		w.Header().Set("Content-Type", "text/plain; charset=utf-8")
		io.WriteString(w, "在 PiuLink 客户端选择「添加电脑」，粘贴完整邀请链接。首次连接请在 Host 确认配对码。")
		return
	}
	if r.Method != "POST" || r.URL.RawQuery != "" {
		http.NotFound(w, r)
		return
	}
	if r.URL.Path == prefix+"v1/resolve-code" {
		d.handleResolveCode(w, r)
		return
	}
	bearer, ok := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
	if !ok || !credential.MatchString(bearer) {
		w.WriteHeader(401)
		return
	}
	if strings.HasPrefix(r.URL.Path, prefix+"v2/") {
		punches.serve(w, r, bearer, d)
		return
	}
	if strings.HasPrefix(r.URL.Path, prefix+"v3/") {
		punches.serveV3(w, r, bearer, d)
		return
	}
	switch r.URL.Path {
	case prefix + "v1/publish":
		var req publishRequest
		decoder := json.NewDecoder(http.MaxBytesReader(w, r.Body, 2048))
		decoder.DisallowUnknownFields()
		if decoder.Decode(&req) != nil || !errors.Is(decoder.Decode(new(any)), io.EOF) ||
			!uuid.MatchString(req.HostID) || len(req.Addresses) > 12 {
			w.WriteHeader(400)
			return
		}
		if req.RemoteCode != "" && (!remoteCodePattern.MatchString(req.RemoteCode) || req.HostKey == "") {
			w.WriteHeader(400)
			return
		}
		if req.HostKey != "" && !hostKeyPattern.MatchString(req.HostKey) {
			w.WriteHeader(400)
			return
		}
		if req.LanHints != "" && !isValidLanHints(req.LanHints) {
			w.WriteHeader(400)
			return
		}
		seen := map[string]bool{}
		addresses := []string{}
		for _, addr := range req.Addresses {
			ip, valid := candidate(addr)
			if !valid {
				w.WriteHeader(400)
				return
			}
			if !seen[ip] {
				seen[ip] = true
				addresses = append(addresses, ip)
			}
		}
		// The deployment proxy overwrites this header with its actual peer IP.
		if ip, valid := candidate(resolvePeerIP(r)); valid && !seen[ip] {
			addresses = append(addresses, ip)
		}
		if len(addresses) == 0 {
			w.WriteHeader(400)
			return
		}
		p := presence{
			HostID:    req.HostID,
			Addresses: addresses,
		}
		key := roomKey(bearer, p.HostID)
		peer := resolvePeerIP(r)
		d.Lock()
		defer d.Unlock()
		now := d.now()
		if previous, exists := d.rooms[key]; !exists || previous.peer != peer {
			count := 0
			for k, v := range d.rooms {
				if !now.Before(v.until) {
					delete(d.rooms, k)
				} else if v.peer == peer {
					count++
				}
			}
			for k, v := range d.webRooms {
				if !now.Before(v.until) {
					delete(d.webRooms, k)
				}
			}
			if count >= 32 {
				w.WriteHeader(429)
				return
			}
			if len(d.rooms) >= maxRooms {
				w.WriteHeader(503)
				return
			}
		}
		d.rooms[key] = entry{p, now.Add(lease), peer}
		if req.RemoteCode != "" {
			if d.codes == nil {
				d.codes = make(map[string]codeEntry)
			}
			existing, exists := d.codes[req.RemoteCode]
			if !exists || !now.Before(existing.until) || existing.room == key {
				for c, ce := range d.codes {
					if ce.room == key && c != req.RemoteCode {
						delete(d.codes, c)
					}
				}
				d.codes[req.RemoteCode] = codeEntry{
					room:      key,
					hostID:    p.HostID,
					hostKey:   req.HostKey,
					addresses: addresses,
					lanHints:  req.LanHints,
					until:     now.Add(lease),
					peer:      peer,
				}
			}
		}
		defaultUsageStats.RecordPublish(key, len(d.rooms), now)
		w.WriteHeader(204)
	case prefix + "v1/revoke":
		var req struct {
			HostID string `json:"hostId"`
		}
		decoder := json.NewDecoder(http.MaxBytesReader(w, r.Body, 2048))
		decoder.DisallowUnknownFields()
		if decoder.Decode(&req) != nil || !errors.Is(decoder.Decode(new(any)), io.EOF) ||
			!uuid.MatchString(req.HostID) {
			w.WriteHeader(400)
			return
		}
		key := roomKey(bearer, req.HostID)
		now := d.now()
		d.Lock()
		delete(d.rooms, key)
		for c, ce := range d.codes {
			if ce.room == key {
				delete(d.codes, c)
			}
		}
		d.Unlock()
		punches.revokeRoom(key, now)
		w.WriteHeader(204)
	case prefix + "v1/resolve":
		if r.ContentLength != 0 {
			w.WriteHeader(400)
			return
		}
		if peer := resolvePeerIP(r); peer != "" {
			if ok, retry := d.resolveRateLimiter().allow(peer, d.now()); !ok {
				secs := int(retry.Seconds()) + 1
				if secs < 1 {
					secs = 1
				}
				w.Header().Set("Retry-After", strconv.Itoa(secs))
				w.WriteHeader(http.StatusTooManyRequests)
				return
			}
		}
		d.Lock()
		e, exists := d.rooms[bearer]
		if exists && !d.now().Before(e.until) {
			delete(d.rooms, bearer)
			exists = false
		}
		d.Unlock()
		if !exists {
			w.WriteHeader(404)
			return
		}
		defaultUsageStats.RecordResolve(bearer, resolvePeerIP(r), d.now())
		w.Header().Set("Content-Type", "application/json")
		if err := json.NewEncoder(w).Encode(e.presence); err != nil {
			log.Printf("encode v1/resolve response failed: %v", err)
		}
	default:
		http.NotFound(w, r)
	}
}

func (d *directory) handleResolveCode(w http.ResponseWriter, r *http.Request) {
	now := d.now()
	peer := resolvePeerIP(r)
	if peer == "" {
		w.WriteHeader(http.StatusForbidden)
		return
	}
	if ok, retry := d.codeResolveRateLimiter().allow(peer, now); !ok {
		secs := int(retry.Seconds()) + 1
		if secs < 1 {
			secs = 1
		}
		w.Header().Set("Retry-After", strconv.Itoa(secs))
		w.WriteHeader(http.StatusTooManyRequests)
		return
	}
	if ok, retry := d.codeResolveGlobalRateLimiter().allow("0.0.0.0", now); !ok {
		secs := int(retry.Seconds()) + 1
		if secs < 1 {
			secs = 1
		}
		w.Header().Set("Retry-After", strconv.Itoa(secs))
		w.WriteHeader(http.StatusTooManyRequests)
		return
	}
	var req struct {
		Code string `json:"code"`
	}
	decoder := json.NewDecoder(http.MaxBytesReader(w, r.Body, 256))
	decoder.DisallowUnknownFields()
	if decoder.Decode(&req) != nil || !errors.Is(decoder.Decode(new(any)), io.EOF) {
		w.WriteHeader(400)
		return
	}
	cleaned := strings.Map(func(r rune) rune {
		if unicode.IsSpace(r) || r == '-' || r == '－' || r == '–' || r == '—' {
			return -1
		}
		return r
	}, req.Code)
	if !remoteCodePattern.MatchString(cleaned) {
		w.WriteHeader(400)
		return
	}
	d.Lock()
	ce, exists := d.codes[cleaned]
	if exists && !now.Before(ce.until) {
		delete(d.codes, cleaned)
		exists = false
	}
	d.Unlock()
	if !exists {
		w.WriteHeader(404)
		return
	}
	defaultUsageStats.RecordResolve(ce.room, peer, now)
	resp := struct {
		Room      string   `json:"room"`
		HostID    string   `json:"hostId"`
		HostKey   string   `json:"hostKey"`
		Addresses []string `json:"addresses"`
		LanHints  string   `json:"lanHints"`
	}{
		Room:      ce.room,
		HostID:    ce.hostID,
		HostKey:   ce.hostKey,
		Addresses: ce.addresses,
		LanHints:  ce.lanHints,
	}
	w.Header().Set("Content-Type", "application/json")
	if err := json.NewEncoder(w).Encode(resp); err != nil {
		log.Printf("encode v1/resolve-code response failed: %v", err)
	}
}

func main() {
	if len(os.Args) == 2 && os.Args[1] == "--public-status-proxy" {
		ctx, stop := signal.NotifyContext(context.Background(), syscall.SIGINT, syscall.SIGTERM)
		defer stop()
		if err := servePublicStatusProxy(ctx); err != nil {
			log.Fatal(err)
		}
		return
	}
	stun, err := net.ListenUDP("udp4", &net.UDPAddr{Port: 3478})
	if err != nil {
		log.Fatal(err)
	}
	defer stun.Close()
	go serveSTUN(stun)
	altPort := stunAltPort()
	if altPort > 0 && altPort != 3478 {
		if stunAlt, err := net.ListenUDP("udp4", &net.UDPAddr{Port: altPort}); err == nil {
			defer stunAlt.Close()
			go serveSTUN(stunAlt)
		} else {
			log.Printf("optional udp4 STUN alt port %d disabled: %v", altPort, err)
		}
	}
	ports := []int{3478}
	if altPort > 0 && altPort != 3478 {
		ports = append(ports, altPort)
	}
	for _, port := range ports {
		if stunV6, err := net.ListenUDP("udp6", &net.UDPAddr{Port: port}); err == nil {
			defer stunV6.Close()
			go serveSTUN(stunV6)
		} else {
			log.Printf("optional udp6 STUN port %d disabled: %v", port, err)
		}
	}
	ctx, stop := signal.NotifyContext(context.Background(), syscall.SIGINT, syscall.SIGTERM)
	defer stop()
	bgCtx, cancelBg := context.WithCancel(ctx)
	defer cancelBg()
	if tcpRelayLn, err := startOptionalTCPRelay(bgCtx); err != nil {
		log.Printf("optional TCP anti-QoS relay disabled: %v", err)
	} else if tcpRelayLn != nil {
		defer tcpRelayLn.Close()
	}

	d := &directory{
		rooms:    make(map[string]entry),
		codes:    make(map[string]codeEntry),
		webRooms: make(map[string]*webRoom),
		now:      time.Now,
	}
	var bgWG sync.WaitGroup
	bgWG.Add(2)
	go func() {
		defer bgWG.Done()
		ticker := time.NewTicker(lease)
		defer ticker.Stop()
		for {
			select {
			case <-bgCtx.Done():
				return
			case now := <-ticker.C:
				d.pruneExpired(now)
			}
		}
	}()
	go func() {
		defer bgWG.Done()
		ticker := time.NewTicker(5 * time.Second)
		defer ticker.Stop()
		for {
			select {
			case <-bgCtx.Done():
				return
			case now := <-ticker.C:
				punches.PruneExpired(now)
			}
		}
	}()
	server := &http.Server{
		Addr:              "127.0.0.1:5086",
		Handler:           d,
		ReadTimeout:       4 * time.Second,
		ReadHeaderTimeout: 3 * time.Second,
		WriteTimeout:      40 * time.Second,
		IdleTimeout:       60 * time.Second,
		MaxHeaderBytes:    4096,
		BaseContext:       func(net.Listener) context.Context { return ctx },
	}
	if err := serveHTTPWithGracefulShutdown(ctx, server, nil, defaultUsageStats, 10*time.Second, cancelBg, &bgWG); err != nil {
		log.Fatal(err)
	}
}

func serveHTTPWithGracefulShutdown(ctx context.Context, server *http.Server, ln net.Listener, stats *usageStatsTracker, shutdownTimeout time.Duration, cancelBg context.CancelFunc, bgWG *sync.WaitGroup) error {
	waitBg := func() {
		if cancelBg != nil {
			cancelBg()
		}
		if bgWG != nil {
			bgWG.Wait()
		}
	}
	errCh := make(chan error, 1)
	go func() {
		var err error
		if ln != nil {
			err = server.Serve(ln)
		} else {
			err = server.ListenAndServe()
		}
		if err != nil && !errors.Is(err, http.ErrServerClosed) {
			errCh <- err
			return
		}
		errCh <- nil
	}()

	select {
	case err := <-errCh:
		waitBg()
		if stats != nil {
			stats.Flush(time.Now())
		}
		return err
	case <-ctx.Done():
		if shutdownTimeout <= 0 {
			shutdownTimeout = 10 * time.Second
		}
		shutdownCtx, cancel := context.WithTimeout(context.Background(), shutdownTimeout)
		defer cancel()
		shutdownErr := server.Shutdown(shutdownCtx)
		if shutdownErr != nil {
			_ = server.Close()
		}
		serveErr := <-errCh
		waitBg()
		if stats != nil {
			stats.Flush(time.Now())
		}
		if shutdownErr != nil {
			return shutdownErr
		}
		return serveErr
	}
}
