package main

import (
	"bytes"
	"crypto/hmac"
	"crypto/sha1"
	"crypto/sha256"
	"crypto/sha512"
	_ "embed"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"log"
	"net/http"
	"os"
	"strconv"
	"strings"
	"time"
)

//go:embed web.html
var webPageRaw []byte

//go:embed web.js
var webScript []byte

var webPage = func() []byte {
	sum := sha512.Sum384(webScript)
	sri := "sha384-" + base64.StdEncoding.EncodeToString(sum[:])
	tag := `<script src="./web.js" integrity="` + sri + `" crossorigin="anonymous" defer></script>`
	return bytes.Replace(webPageRaw, []byte(`<script src="./web.js" defer></script>`), []byte(tag), 1)
}()

const (
	webTurnCredentialTTL     = 10 * time.Minute
	maxWebIceRequestsPerRoom = 8
)

type webRoom struct {
	until, offerUntil time.Time
	id, state, peer   string
	offer, answer     webDescription
	iceCount          int
}
type webDescription struct {
	SDP string `json:"sdp"`
	MAC string `json:"mac"`
}

func (s webDescription) valid() bool {
	return len(s.SDP) <= 24000 && strings.HasPrefix(s.SDP, "v=0\r\n") &&
		strings.Contains(s.SDP, "\r\nm=application ") && strings.Contains(s.SDP, "a=fingerprint:sha-256 ") &&
		credential.MatchString(s.MAC)
}

type webSignal struct {
	Action      string         `json:"action"`
	ID          string         `json:"id,omitempty"`
	Description webDescription `json:"description,omitempty"`
}

func writeWebRateLimited(w http.ResponseWriter, retry time.Duration) {
	secs := int(retry.Seconds()) + 1
	if secs < 1 {
		secs = 1
	}
	w.Header().Set("Retry-After", strconv.Itoa(secs))
	w.WriteHeader(http.StatusTooManyRequests)
}

func buildWebTurnServer(turnURL, roomKey string, now time.Time) (map[string]any, bool) {
	if secret := strings.TrimSpace(os.Getenv("PIULINK_WEB_TURN_SECRET")); secret != "" {
		expires := now.Add(webTurnCredentialTTL).Unix()
		tag := strings.TrimSpace(os.Getenv("PIULINK_WEB_TURN_USER"))
		if tag == "" {
			prefixLen := min(12, len(roomKey))
			tag = "web-" + roomKey[:prefixLen]
		}
		username := strconv.FormatInt(expires, 10) + ":" + tag
		mac := hmac.New(sha1.New, []byte(secret))
		_, _ = mac.Write([]byte(username))
		credential := base64.StdEncoding.EncodeToString(mac.Sum(nil))
		return map[string]any{
			"urls":       turnURL,
			"username":   username,
			"credential": credential,
		}, true
	}
	user := strings.TrimSpace(os.Getenv("PIULINK_WEB_TURN_USER"))
	pass := strings.TrimSpace(os.Getenv("PIULINK_WEB_TURN_PASS"))
	if user == "" || pass == "" {
		return nil, false
	}
	return map[string]any{
		"urls":       turnURL,
		"username":   user,
		"credential": pass,
	}, true
}

func (d *directory) serveWeb(w http.ResponseWriter, r *http.Request) bool {
	if r.URL.Path == prefix+"web/v1/ice" {
		w.Header().Set("X-Content-Type-Options", "nosniff")
		w.Header().Set("X-Frame-Options", "DENY")
		w.Header().Set("Cache-Control", "no-store")
		if r.Method != "GET" {
			w.WriteHeader(405)
			return true
		}
		key, ok := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
		if !ok || !credential.MatchString(key) {
			w.WriteHeader(401)
			return true
		}
		now := d.now()
		if ok, retry := d.webIceRateLimiter().allow(resolvePeerIP(r), now); !ok {
			writeWebRateLimited(w, retry)
			return true
		}
		d.Lock()
		room := d.webRooms[key]
		active := room != nil && now.Before(room.until)
		overRoomQuota := false
		if active {
			if room.iceCount >= maxWebIceRequestsPerRoom {
				overRoomQuota = true
			} else {
				room.iceCount++
			}
		}
		d.Unlock()
		if !active {
			w.WriteHeader(404)
			return true
		}
		if overRoomQuota {
			writeWebRateLimited(w, time.Minute)
			return true
		}
		stunHost := strings.TrimSpace(os.Getenv("PIULINK_PUBLIC_STUN_HOST"))
		if stunHost == "" {
			stunHost = "piulink.atipiu.org"
		}
		urls := []string{"stun:" + stunHost + ":3478"}
		for _, extra := range extraStunServers {
			urls = append(urls, "stun:"+extra)
		}
		servers := []map[string]any{{"urls": urls}}
		if turn := strings.TrimSpace(os.Getenv("PIULINK_WEB_TURN_URL")); turn != "" {
			if turnEntry, hasTurn := buildWebTurnServer(turn, key, now); hasTurn {
				servers = append(servers, turnEntry)
			}
		}
		w.Header().Set("Content-Type", "application/json")
		if err := json.NewEncoder(w).Encode(map[string]any{"iceServers": servers}); err != nil {
			log.Printf("encode web/v1/ice response failed: %v", err)
		}
		return true
	}
	host := r.URL.Path == prefix+"web/v1/host"
	connect := r.URL.Path == prefix+"web/v1/connect"
	webEntry := r.URL.Path == prefix+"web"
	if !host && !connect && !webEntry && r.URL.Path != prefix+"web.js" {
		return false
	}
	w.Header().Set("X-Content-Type-Options", "nosniff")
	w.Header().Set("X-Frame-Options", "DENY")
	w.Header().Set("Cross-Origin-Opener-Policy", "same-origin")
	w.Header().Set("Cross-Origin-Resource-Policy", "same-origin")
	w.Header().Set("Content-Security-Policy", "default-src 'none'; script-src 'self'; style-src 'unsafe-inline'; img-src blob:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'")
	if r.URL.RawQuery != "" && (!webEntry || credential.MatchString(r.URL.RawQuery)) {
		http.NotFound(w, r)
		return true
	}
	if !host && !connect {
		if r.Method != "GET" && r.Method != "HEAD" {
			w.WriteHeader(405)
			return true
		}
		data, mime := webPage, "text/html; charset=utf-8"
		if strings.HasSuffix(r.URL.Path, ".js") {
			data, mime = webScript, "text/javascript; charset=utf-8"
		}
		w.Header().Set("Content-Type", mime)
		w.Header().Set("X-PiuLink-Presentation", "1")
		if r.Method == "GET" {
			w.Write(data)
		}
		return true
	}
	if r.Method != "POST" {
		w.WriteHeader(405)
		return true
	}
	key, ok := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
	if !ok || !credential.MatchString(key) {
		w.WriteHeader(401)
		return true
	}
	var q webSignal
	decoder := json.NewDecoder(http.MaxBytesReader(w, r.Body, 32768))
	decoder.DisallowUnknownFields()
	if decoder.Decode(&q) != nil || !errors.Is(decoder.Decode(new(any)), io.EOF) {
		w.WriteHeader(400)
		return true
	}
	if host {
		digest := sha256.Sum256([]byte("piulink-web-room\n" + key))
		key = hex.EncodeToString(digest[:])
	}
	var result *webSignal
	d.Lock()
	defer func() {
		d.Unlock()
		if result != nil {
			if err := json.NewEncoder(w).Encode(result); err != nil {
				log.Printf("encode web signal response failed: %v", err)
			}
		}
	}()
	now := d.now()
	if d.webRooms == nil {
		d.webRooms = make(map[string]*webRoom)
	}
	for k, v := range d.webRooms {
		if !now.Before(v.until) {
			delete(d.webRooms, k)
		}
	}
	room := d.webRooms[key]
	if host && q.Action == "poll" {
		if room == nil {
			rawPeer := resolvePeerIP(r)
			if ok, retry := d.webHostRateLimiterLocked().allow(rawPeer, now); !ok {
				writeWebRateLimited(w, retry)
				return true
			}
			if len(d.webRooms) >= 256 {
				w.WriteHeader(503)
				return true
			}
			peer := normalizePeerKey(rawPeer)
			count := 0
			for _, v := range d.webRooms {
				if normalizePeerKey(v.peer) == peer {
					count++
				}
			}
			if count >= 32 {
				w.WriteHeader(429)
				return true
			}
			room = &webRoom{peer: peer}
			d.webRooms[key] = room
		}
		room.until = now.Add(90 * time.Second)
	}
	if room == nil {
		w.WriteHeader(404)
		return true
	}
	if room.id != "" && !now.Before(room.offerUntil) {
		room.id = ""
		room.state = ""
		room.offer = webDescription{}
		room.answer = webDescription{}
	}
	w.Header().Set("Content-Type", "application/json")
	reply := func(state string, desc webDescription) {
		result = &webSignal{Action: state, ID: room.id, Description: desc}
	}
	switch {
	case host && q.Action == "close":
		delete(d.webRooms, key)
		w.WriteHeader(204)
	case host && q.Action == "poll":
		if room.state == "waiting" {
			reply("offer", room.offer)
		} else if room.state == "cancelled" {
			reply("cancelled", webDescription{})
		} else {
			reply("idle", webDescription{})
		}
	case host && (q.Action == "answer" || q.Action == "reject"):
		if room.id == "" || room.id != q.ID {
			w.WriteHeader(409)
			break
		}
		if q.Action == "answer" && !q.Description.valid() {
			w.WriteHeader(400)
			break
		}
		if room.state != "waiting" && (room.state != q.Action || room.answer != q.Description) {
			w.WriteHeader(409)
			break
		}
		room.state = q.Action
		room.answer = q.Description
		w.WriteHeader(204)
	case connect && q.Action == "cancel":
		if !credential.MatchString(q.ID) || room.id != q.ID || (room.state != "waiting" && room.state != "cancelled") {
			w.WriteHeader(409)
			break
		}
		room.state = "cancelled"
		w.WriteHeader(204)
	case connect && (q.Action == "offer" || q.Action == "poll"):
		if !credential.MatchString(q.ID) {
			w.WriteHeader(400)
			break
		}
		if q.Action == "offer" {
			if !q.Description.valid() {
				w.WriteHeader(400)
				break
			}
			if room.id == "" {
				room.id = q.ID
				room.offer = q.Description
				room.state = "waiting"
				room.offerUntil = now.Add(75 * time.Second)
			}
			if room.offer != q.Description {
				w.WriteHeader(409)
				break
			}
		}
		if room.id != q.ID {
			w.WriteHeader(409)
			break
		}
		reply(room.state, room.answer)
	default:
		w.WriteHeader(400)
	}
	return true
}
