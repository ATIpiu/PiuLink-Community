package main

import (
	"net"
	"strings"
	"sync"
	"time"
)

// normalizePeerKey maps IPv4-mapped IPv6 addresses to IPv4 and aggregates IPv6
// peers to their /64 prefix so a single IPv6 /64 allocation cannot exhaust
// per-IP rate-limiter or STUN tables.
func normalizePeerKey(raw string) string {
	trimmed := strings.TrimSpace(raw)
	if trimmed == "" {
		return "_unknown"
	}
	parsed := net.ParseIP(trimmed)
	if parsed == nil {
		return "invalid"
	}
	if v4 := parsed.To4(); v4 != nil {
		return v4.String()
	}
	v6 := parsed.To16()
	if v6 == nil {
		return "invalid"
	}
	return v6.Mask(net.CIDRMask(64, 128)).String() + "/64"
}

type rateBucket struct {
	count int
	reset time.Time
}

// ipRateLimiter enforces bounded fixed-window per-IP request quotas without
// unbounded memory growth under IP-spoofing or DDoS floods.
type ipRateLimiter struct {
	sync.Mutex
	limit      int
	window     time.Duration
	maxEntries int
	buckets    map[string]rateBucket
}

func newIPRateLimiter(limit int, window time.Duration, maxEntries int) *ipRateLimiter {
	return &ipRateLimiter{
		limit:      limit,
		window:     window,
		maxEntries: maxEntries,
		buckets:    make(map[string]rateBucket),
	}
}

func (l *ipRateLimiter) allow(ip string, now time.Time) (bool, time.Duration) {
	ip = normalizePeerKey(ip)
	l.Lock()
	defer l.Unlock()

	if b, ok := l.buckets[ip]; ok {
		if now.Before(b.reset) {
			if b.count >= l.limit {
				return false, b.reset.Sub(now)
			}
			b.count++
			l.buckets[ip] = b
			return true, 0
		}
		delete(l.buckets, ip)
	}

	if len(l.buckets) >= l.maxEntries {
		for k, v := range l.buckets {
			if !now.Before(v.reset) {
				delete(l.buckets, k)
			}
		}
		if len(l.buckets) >= l.maxEntries {
			// Table saturated by distinct active peers; shed new traffic safely.
			return false, l.window
		}
	}

	l.buckets[ip] = rateBucket{count: 1, reset: now.Add(l.window)}
	return true, 0
}

func (l *ipRateLimiter) prune(now time.Time) {
	l.Lock()
	for k, v := range l.buckets {
		if !now.Before(v.reset) {
			delete(l.buckets, k)
		}
	}
	l.Unlock()
}

func (l *ipRateLimiter) resetAll() {
	l.Lock()
	clear(l.buckets)
	l.Unlock()
}
