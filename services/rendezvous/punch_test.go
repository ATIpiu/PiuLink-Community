package main

import (
	"bytes"
	"encoding/base64"
	"encoding/json"
	"net"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

func TestOpeningRetryKeepsOriginalRoleTicket(t *testing.T) {
	now := time.Now()
	room, other := strings.Repeat("a", 64), strings.Repeat("b", 64)
	until := now.Add(time.Minute)
	state := punchState{calls: map[string]*call{}, hosts: map[string]hostPoll{room: {until: until}, other: {until: until}}}
	d := directory{now: func() time.Time { return now }, rooms: map[string]entry{room: {until: until}, other: {until: until}}}
	server := httptest.NewTLSServer(nil)
	defer server.Close()
	o := offer{ID: strings.Repeat("d", 32), Time: now.Unix(), Cert: base64.StdEncoding.EncodeToString(server.Certificate().Raw), Signature: "signed", Wrapped: "wrapped"}
	send := func(key string, o offer, want int) string {
		t.Helper()
		body, _ := json.Marshal(o)
		req := httptest.NewRequest("POST", prefix+"v2/open", bytes.NewReader(body))
		w := httptest.NewRecorder()
		state.serve(w, req, key, &d)
		if w.Code != want {
			t.Fatalf("status %d, want %d", w.Code, want)
		}
		return w.Body.String()
	}
	first := send(room, o, 200)
	state.hosts[room] = hostPoll{until: until, busy: true}
	if second := send(room, o, 200); second != first || len(state.calls) != 1 {
		t.Fatal("identical opening request allocated twice")
	}
	newOffer := o
	newOffer.ID = strings.Repeat("e", 32)
	send(room, newOffer, 429)
	if len(state.calls) != 1 {
		t.Fatal("A busy Host allocated an additional call")
	}
	send(other, o, 409)
	o.Signature = "different"
	send(room, o, 409)
}

func TestSupersededHostPollCannotConsumeNewOffer(t *testing.T) {
	now := time.Now()
	owner := strings.Repeat("a", 64)
	hostID := "00000000-0000-4000-8000-000000000001"
	room := roomKey(owner, hostID)
	server := httptest.NewTLSServer(nil)
	defer server.Close()
	state := punchState{calls: map[string]*call{}, hosts: map[string]hostPoll{}}
	d := directory{now: func() time.Time { return now }, rooms: map[string]entry{room: {until: now.Add(time.Minute)}}}
	body, _ := json.Marshal(map[string]string{"hostId": hostID, "cert": base64.StdEncoding.EncodeToString(server.Certificate().Raw)})
	req := httptest.NewRequest("POST", prefix+"v2/host", bytes.NewReader(body))
	req.Header.Set("Prefer", "wait=5")
	w := httptest.NewRecorder()
	done := make(chan struct{})
	go func() { defer close(done); state.serve(w, req, owner, &d) }()
	deadline := time.Now().Add(2 * time.Second)
	for {
		state.Lock()
		if state.hostWake[room] != nil {
			break
		}
		state.Unlock()
		if time.Now().After(deadline) {
			t.Fatal("poll did not park")
		}
		time.Sleep(time.Millisecond)
	}
	cur := state.hosts[room]
	cur.seq++
	cur.busy = true
	state.hosts[room] = cur
	pending := &call{room: room, offer: offer{ID: strings.Repeat("1", 32)}, expires: now.Add(time.Minute)}
	state.calls[pending.offer.ID] = pending
	state.wakeHostLocked(room)
	state.Unlock()
	<-done
	if w.Code != 204 || !pending.lastOffered.IsZero() || !state.hosts[room].busy {
		t.Fatal("stale poll consumed a new offer")
	}
}

func TestHostRecoversMissingPollReply(t *testing.T) {
	now := time.Now()
	owner := strings.Repeat("a", 64)
	hostID := "00000000-0000-4000-8000-000000000001"
	room := roomKey(owner, hostID)
	server := httptest.NewTLSServer(nil)
	defer server.Close()
	pending := &call{room: room, offer: offer{ID: strings.Repeat("1", 32)}, expires: now.Add(time.Minute), tickets: [2]string{"source", "host"}}
	state := punchState{calls: map[string]*call{pending.offer.ID: pending}, hosts: map[string]hostPoll{}}
	d := directory{now: func() time.Time { return now }, rooms: map[string]entry{room: {until: now.Add(time.Minute)}}}
	body, _ := json.Marshal(map[string]string{"hostId": hostID, "cert": base64.StdEncoding.EncodeToString(server.Certificate().Raw)})
	poll := func(want int, busy bool) string {
		t.Helper()
		req := httptest.NewRequest("POST", prefix+"v2/host", bytes.NewReader(body))
		if busy {
			req.Header.Set("X-PiuLink-Host-Busy", "1")
		}
		w := httptest.NewRecorder()
		state.serve(w, req, owner, &d)
		if w.Code != want {
			t.Fatalf("poll status %d, want %d", w.Code, want)
		}
		return w.Body.String()
	}
	first := poll(200, false)
	poll(204, false)
	now = now.Add(5 * time.Second)
	poll(204, true)
	if host := state.hosts[room]; !host.busy || !host.until.Equal(now.Add(hostPollBaseTTL)) {
		t.Fatal("Busy heartbeat did not refresh the Host registration")
	}
	if retry := poll(200, false); retry != first {
		t.Fatal("redelivery changed the signed offer or ticket")
	}
	pending.ice[1] = &iceInfo{}
	now = now.Add(5 * time.Second)
	poll(204, false)
}

func TestInvitationIdentityReportsOnlyCurrentHostPublicPreference(t *testing.T) {
	now := time.Now()
	owner := strings.Repeat("a", 64)
	hostID := "00000000-0000-4000-8000-000000000001"
	room := roomKey(owner, hostID)
	server := httptest.NewTLSServer(nil)
	defer server.Close()
	cert := base64.StdEncoding.EncodeToString(server.Certificate().Raw)
	body, _ := json.Marshal(map[string]string{"hostId": hostID, "cert": cert})
	state := punchState{calls: map[string]*call{}, hosts: map[string]hostPoll{}}
	d := directory{now: func() time.Time { return now }, rooms: map[string]entry{room: {until: now.Add(time.Minute)}}}
	for _, status := range []string{"enabled", "disabled", ""} {
		poll := httptest.NewRequest("POST", prefix+"v2/host", bytes.NewReader(body))
		poll.Header.Set("X-PiuLink-Public-Direct", status)
		recorder := httptest.NewRecorder()
		state.serve(recorder, poll, owner, &d)
		if recorder.Code != 204 {
			t.Fatalf("Host heartbeat returned %d", recorder.Code)
		}
		identity := httptest.NewRequest("POST", prefix+"v2/identity", nil)
		identity.Header.Set("X-PiuLink-Public-Direct", "enabled")
		recorder = httptest.NewRecorder()
		state.serve(recorder, identity, room, &d)
		var reply map[string]string
		if recorder.Code != 200 || json.Unmarshal(recorder.Body.Bytes(), &reply) != nil ||
			reply["cert"] != cert || reply["publicDirect"] != status {
			t.Fatal("Identity did not reflect the Host heartbeat")
		}
	}
	now = now.Add(hostPollBaseTTL + time.Second)
	recorder := httptest.NewRecorder()
	state.serve(recorder, httptest.NewRequest("POST", prefix+"v2/identity", nil), room, &d)
	if recorder.Code != 404 {
		t.Fatal("Expired Host heartbeat was reported as current")
	}
}

func TestDirectOnlyExchange(t *testing.T) {
	now := time.Now()
	id := strings.Repeat("1", 32)
	call := &call{expires: now.Add(time.Minute), tickets: [2]string{strings.Repeat("a", 64), strings.Repeat("b", 64)}}
	punches.calls[id] = call
	defer delete(punches.calls, id)
	d := &directory{now: func() time.Time { return now }}
	source := iceInfo{User: "abcde", Password: strings.Repeat("x", 24), Proof: strings.Repeat("p", 43),
		Candidates: []string{"123456 1 udp 2130706431 192.168.10.15 55000 typ host ufrag abcde generation 0"}}
	host := source
	host.Fingerprint = strings.Repeat("f", 64)
	host.Candidates = []string{"456 1 udp 100 203.0.113.40 50000 typ srflx raddr 192.168.5.1 rport 50000 ufrag abcde generation 0"}
	send := func(key string, info iceInfo, want int) string {
		t.Helper()
		b, _ := json.Marshal(map[string]any{"id": id, "info": info})
		r := httptest.NewRequest("POST", prefix+"v2/exchange", bytes.NewReader(b))
		r.Header.Set("Authorization", "Bearer "+key)
		w := httptest.NewRecorder()
		d.ServeHTTP(w, r)
		if w.Code != want {
			t.Fatalf("got %d want %d", w.Code, want)
		}
		return w.Body.String()
	}
	send(strings.Repeat("c", 64), source, 403)
	relay := source
	relay.Candidates = []string{"123 1 udp 1 203.0.113.40 1 typ relay"}
	send(call.tickets[0], relay, 400)
	send(call.tickets[0], source, 204)
	overwritten := source
	overwritten.Password = "replacement"
	send(call.tickets[0], overwritten, 204)
	if !strings.Contains(send(call.tickets[1], host, 200), source.Password) {
		t.Fatal("source description changed")
	}
	if !strings.Contains(send(call.tickets[0], source, 200), host.Fingerprint) {
		t.Fatal("missing authenticated host description")
	}
	now = now.Add(time.Minute)
	send(call.tickets[0], source, 404)
}

func TestSTUNBindingOnly(t *testing.T) {
	s, e := net.ListenUDP("udp4", &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1)})
	if e != nil {
		t.Fatal(e)
	}
	defer s.Close()
	go serveSTUN(s)
	c, e := net.DialUDP("udp4", nil, s.LocalAddr().(*net.UDPAddr))
	if e != nil {
		t.Fatal(e)
	}
	defer c.Close()
	req := []byte{0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12}
	c.SetDeadline(time.Now().Add(time.Second))
	c.Write(req)
	var out [40]byte
	n, e := c.Read(out[:])
	if e != nil || n != 32 || out[0] != 1 || out[1] != 1 || !bytes.Equal(out[8:20], req[8:20]) || out[21] != 0x20 {
		t.Fatal("invalid Binding response", e)
	}
	req[1] = 3 // TURN Allocate
	c.Write(req)
	c.SetReadDeadline(time.Now().Add(80 * time.Millisecond))
	if _, e = c.Read(out[:]); e == nil {
		t.Fatal("TURN request received a response")
	}
}

func TestSTUNBindingIPv6(t *testing.T) {
	s, e := net.ListenUDP("udp6", &net.UDPAddr{IP: net.IPv6loopback})
	if e != nil {
		t.Skip("IPv6 loopback unavailable:", e)
	}
	defer s.Close()
	go serveSTUN(s)
	c, e := net.DialUDP("udp6", nil, s.LocalAddr().(*net.UDPAddr))
	if e != nil {
		t.Fatal(e)
	}
	defer c.Close()
	cookie := []byte{0x21, 0x12, 0xa4, 0x42}
	txid := []byte{1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12}
	req := append([]byte{0, 1, 0, 0}, cookie...)
	req = append(req, txid...)
	c.SetDeadline(time.Now().Add(time.Second))
	c.Write(req)
	var out [64]byte
	n, e := c.Read(out[:])
	if e != nil || n != 44 || out[0] != 1 || out[1] != 1 || out[21] != 0x20 || out[25] != 0x02 {
		t.Fatalf("invalid IPv6 Binding response: n=%d err=%v", n, e)
	}
	var ip [16]byte
	for i := 0; i < 4; i++ {
		ip[i] = out[28+i] ^ cookie[i]
	}
	for i := 0; i < 12; i++ {
		ip[4+i] = out[32+i] ^ txid[i]
	}
	if !net.IP(ip[:]).Equal(net.IPv6loopback) {
		t.Fatalf("decoded IPv6 %v != ::1", net.IP(ip[:]))
	}
	req[1] = 3 // TURN Allocate
	c.Write(req)
	c.SetReadDeadline(time.Now().Add(80 * time.Millisecond))
	if _, e = c.Read(out[:]); e == nil {
		t.Fatal("TURN request on IPv6 received a response")
	}
}

func TestV3SignalWakesPollAndStopsHostRedelivery(t *testing.T) {
	now := time.Now()
	owner := strings.Repeat("a", 64)
	hostID := "00000000-0000-4000-8000-000000000009"
	room := roomKey(owner, hostID)
	id := strings.Repeat("9", 32)
	c := &call{
		room:    room,
		offer:   offer{ID: id},
		expires: now.Add(time.Minute),
		tickets: [2]string{strings.Repeat("a", 64), strings.Repeat("b", 64)},
	}
	punches.calls[id] = c
	defer delete(punches.calls, id)
	d := &directory{now: func() time.Time { return now }, rooms: map[string]entry{room: {until: now.Add(time.Minute)}}}

	pollDone := make(chan *httptest.ResponseRecorder, 1)
	go func() {
		body, _ := json.Marshal(map[string]any{"id": id, "afterSeq": 0, "waitMs": 2000})
		req := httptest.NewRequest("POST", prefix+"v3/poll", bytes.NewReader(body))
		req.Header.Set("Authorization", "Bearer "+c.tickets[0])
		w := httptest.NewRecorder()
		d.ServeHTTP(w, req)
		pollDone <- w
	}()

	time.Sleep(25 * time.Millisecond)
	sigBody, _ := json.Marshal(map[string]any{
		"id":      id,
		"payload": map[string]any{"v": 3, "type": "hello", "seq": 1},
	})
	sigReq := httptest.NewRequest("POST", prefix+"v3/signal", bytes.NewReader(sigBody))
	sigReq.Header.Set("Authorization", "Bearer "+c.tickets[1])
	sigW := httptest.NewRecorder()
	d.ServeHTTP(sigW, sigReq)
	if sigW.Code != 200 {
		t.Fatalf("signal status %d, want 200", sigW.Code)
	}

	select {
	case resp := <-pollDone:
		if resp.Code != 200 || !strings.Contains(resp.Body.String(), `"peerMode":"v3"`) || !strings.Contains(resp.Body.String(), `"seq":1`) {
			t.Fatalf("unexpected poll response: code=%d body=%s", resp.Code, resp.Body.String())
		}
	case <-time.After(time.Second):
		t.Fatal("v3/signal did not wake blocked v3/poll")
	}

	// Host v2/host poll should not redeliver once v3Seen[1] is true.
	server := httptest.NewTLSServer(nil)
	defer server.Close()
	cert := base64.StdEncoding.EncodeToString(server.Certificate().Raw)
	hostBody, _ := json.Marshal(map[string]string{"hostId": hostID, "cert": cert})
	hostReq := httptest.NewRequest("POST", prefix+"v2/host", bytes.NewReader(hostBody))
	hostReq.Header.Set("Authorization", "Bearer "+owner)
	hostW := httptest.NewRecorder()
	d.ServeHTTP(hostW, hostReq)
	if hostW.Code != 204 {
		t.Fatalf("v2/host redelivered after v3Seen[1]: status=%d", hostW.Code)
	}

	// Queue limit & expiry check: seq 1 ("hello") is essential and must survive
	// rolling eviction when non-essential events push the queue past maxV3Events.
	candBody, _ := json.Marshal(map[string]any{
		"id":      id,
		"payload": map[string]any{"v": 3, "type": "candidates", "seq": 2},
	})
	for i := 2; i <= maxV3Events; i++ {
		w := httptest.NewRecorder()
		r := httptest.NewRequest("POST", prefix+"v3/signal", bytes.NewReader(candBody))
		r.Header.Set("Authorization", "Bearer "+c.tickets[1])
		d.ServeHTTP(w, r)
		if w.Code != 200 {
			t.Fatalf("event %d status %d", i, w.Code)
		}
	}
	overW := httptest.NewRecorder()
	overR := httptest.NewRequest("POST", prefix+"v3/signal", bytes.NewReader(candBody))
	overR.Header.Set("Authorization", "Bearer "+c.tickets[1])
	d.ServeHTTP(overW, overR)
	if overW.Code != 200 {
		t.Fatalf("expected 200 with rolling eviction over event cap, got %d", overW.Code)
	}
	if len(c.v3Events[1]) != maxV3Events {
		t.Fatalf("expected queue bounded to %d, got %d", maxV3Events, len(c.v3Events[1]))
	}
	if c.v3Events[1][0].Seq != 1 || c.v3Events[1][1].Seq != 3 || c.v3Events[1][len(c.v3Events[1])-1].Seq != uint32(maxV3Events+1) {
		t.Fatalf("unexpected seq range after eviction: first=%d second=%d last=%d", c.v3Events[1][0].Seq, c.v3Events[1][1].Seq, c.v3Events[1][len(c.v3Events[1])-1].Seq)
	}

	now = now.Add(2 * time.Minute)
	expW := httptest.NewRecorder()
	expR := httptest.NewRequest("POST", prefix+"v3/signal", bytes.NewReader(sigBody))
	expR.Header.Set("Authorization", "Bearer "+c.tickets[0])
	d.ServeHTTP(expW, expR)
	if expW.Code != 404 {
		t.Fatalf("expected 404 on expired call, got %d", expW.Code)
	}
}

func TestV3PollPaginatesAtClientResponseLimit(t *testing.T) {
	now := time.Now()
	id := strings.Repeat("4", 32)
	c := &call{expires: now.Add(time.Minute), tickets: [2]string{strings.Repeat("c", 64), strings.Repeat("d", 64)}}
	// JSON escaping can make the encoded wire payload larger than the stored event.
	body := json.RawMessage(`{"body":"` + strings.Repeat("<", 3500) + `"}`)
	for i := 1; i <= maxV3Events; i++ {
		c.v3Events[1] = append(c.v3Events[1], signalEvent{Seq: uint32(i), ServerTime: now.UnixMilli(), Payload: body})
	}
	d := &directory{now: func() time.Time { return now }}
	s := &punchState{calls: map[string]*call{id: c}}
	var cursor uint32
	for cursor < maxV3Events {
		body, _ := json.Marshal(map[string]any{"id": id, "afterSeq": cursor})
		rec := httptest.NewRecorder()
		s.serveV3(rec, httptest.NewRequest("POST", prefix+"v3/poll", bytes.NewReader(body)), c.tickets[0], d)
		var batch struct{ Events []signalEvent }
		if rec.Code != 200 || rec.Body.Len() > 32*1024 || json.Unmarshal(rec.Body.Bytes(), &batch) != nil || len(batch.Events) == 0 {
			t.Fatalf("invalid page at cursor %d: status %d, bytes %d", cursor, rec.Code, rec.Body.Len())
		}
		for _, ev := range batch.Events {
			cursor++
			if ev.Seq != cursor {
				t.Fatalf("expected %d, got %d", cursor, ev.Seq)
			}
		}
	}
}

func TestV3PeerFallsBackOnV2Exchange(t *testing.T) {
	now := time.Now()
	id := strings.Repeat("8", 32)
	c := &call{expires: now.Add(time.Minute), tickets: [2]string{strings.Repeat("a", 64), strings.Repeat("b", 64)}}
	punches.calls[id] = c
	defer delete(punches.calls, id)
	d := &directory{now: func() time.Time { return now }}

	pollDone := make(chan *httptest.ResponseRecorder, 1)
	go func() {
		body, _ := json.Marshal(map[string]any{"id": id, "afterSeq": 0, "waitMs": 2000})
		req := httptest.NewRequest("POST", prefix+"v3/poll", bytes.NewReader(body))
		req.Header.Set("Authorization", "Bearer "+c.tickets[0])
		w := httptest.NewRecorder()
		d.ServeHTTP(w, req)
		pollDone <- w
	}()

	time.Sleep(25 * time.Millisecond)
	host := iceInfo{
		User: "abcde", Password: strings.Repeat("x", 24), Proof: strings.Repeat("p", 43),
		Fingerprint: strings.Repeat("f", 64),
		Candidates:  []string{"456 1 udp 100 203.0.113.40 50000 typ srflx raddr 192.168.5.1 rport 50000 ufrag abcde generation 0"},
	}
	b, _ := json.Marshal(map[string]any{"id": id, "info": host})
	r := httptest.NewRequest("POST", prefix+"v2/exchange", bytes.NewReader(b))
	r.Header.Set("Authorization", "Bearer "+c.tickets[1])
	w := httptest.NewRecorder()
	d.ServeHTTP(w, r)
	if w.Code != 204 {
		t.Fatalf("v2/exchange got %d want 204", w.Code)
	}

	select {
	case resp := <-pollDone:
		if resp.Code != 200 || !strings.Contains(resp.Body.String(), `"peerMode":"v2"`) {
			t.Fatalf("unexpected fallback poll response: code=%d body=%s", resp.Code, resp.Body.String())
		}
	case <-time.After(time.Second):
		t.Fatal("v2/exchange did not wake v3 poller")
	}
}

func TestV2OpenRejectsWhenPublicDirectDisabled(t *testing.T) {
	now := time.Now()
	owner := strings.Repeat("a", 64)
	hostID := "12345678-1234-1234-1234-123456789abc"
	room := roomKey(owner, hostID)
	d := &directory{
		rooms: map[string]entry{room: {until: now.Add(time.Minute)}},
		now:   func() time.Time { return now },
	}
	server := httptest.NewTLSServer(nil)
	defer server.Close()
	cert := base64.StdEncoding.EncodeToString(server.Certificate().Raw)

	s := &punchState{
		calls: map[string]*call{},
		hosts: map[string]hostPoll{
			room: {cert: cert, until: now.Add(time.Minute), publicDirect: "disabled"},
		},
	}

	reqBody, _ := json.Marshal(offer{
		ID:        strings.Repeat("1", 32),
		Time:      now.Unix(),
		Cert:      cert,
		Wrapped:   "d3JhcHBlZA==",
		Signature: "c2ln",
	})
	req := httptest.NewRequest("POST", prefix+"v2/open", bytes.NewReader(reqBody))
	w := httptest.NewRecorder()
	s.serve(w, req, room, d)
	if w.Code != 403 {
		t.Fatalf("v2/open when publicDirect=disabled got %d, want 403", w.Code)
	}
}

func TestV2HostLongPollWakesImmediatelyOnOpen(t *testing.T) {
	now := time.Now()
	owner := strings.Repeat("b", 64)
	hostID := "12345678-1234-1234-1234-123456789def"
	room := roomKey(owner, hostID)
	d := &directory{
		rooms: map[string]entry{room: {until: now.Add(5 * time.Minute)}},
		now:   func() time.Time { return now },
	}
	server := httptest.NewTLSServer(nil)
	defer server.Close()
	cert := base64.StdEncoding.EncodeToString(server.Certificate().Raw)

	s := &punchState{
		calls: map[string]*call{},
		hosts: map[string]hostPoll{},
	}

	hostBody, _ := json.Marshal(map[string]string{"hostId": hostID, "cert": cert})
	done := make(chan *httptest.ResponseRecorder, 1)
	go func() {
		req := httptest.NewRequest("POST", prefix+"v2/host", bytes.NewReader(hostBody))
		req.Header.Set("Prefer", "wait=10")
		req.Header.Set("X-PiuLink-Public-Direct", "enabled")
		w := httptest.NewRecorder()
		s.serve(w, req, owner, d)
		done <- w
	}()

	// Wait until the host long-poll has registered in s.hosts.
	deadline := time.Now().Add(time.Second)
	for time.Now().Before(deadline) {
		s.Lock()
		_, registered := s.hosts[room]
		s.Unlock()
		if registered {
			break
		}
		time.Sleep(10 * time.Millisecond)
	}

	offerID := strings.Repeat("9", 32)
	openBody, _ := json.Marshal(offer{
		ID:        offerID,
		Time:      now.Unix(),
		Cert:      cert,
		Wrapped:   "d3JhcHBlZA==",
		Signature: "c2ln",
	})
	openReq := httptest.NewRequest("POST", prefix+"v2/open", bytes.NewReader(openBody))
	openW := httptest.NewRecorder()
	s.serve(openW, openReq, room, d)
	if openW.Code != 200 {
		t.Fatalf("v2/open got %d, want 200", openW.Code)
	}

	select {
	case w := <-done:
		if w.Code != 200 {
			t.Fatalf("woken v2/host got %d, want 200", w.Code)
		}
		if got := w.Header().Get("Preference-Applied"); got != "wait=10" {
			t.Fatalf("Preference-Applied = %q, want wait=10", got)
		}
		var reply struct {
			Offer  offer  `json:"offer"`
			Ticket string `json:"ticket"`
		}
		if err := json.Unmarshal(w.Body.Bytes(), &reply); err != nil {
			t.Fatalf("decode v2/host reply: %v", err)
		}
		if reply.Offer.ID != offerID || reply.Ticket == "" {
			t.Fatalf("unexpected v2/host reply: %+v", reply)
		}
	case <-time.After(time.Second):
		t.Fatal("v2/open did not wake blocked v2/host long-poll")
	}
}

func TestPruneLockedRemovesUnusedHostWakeEntries(t *testing.T) {
	now := time.Unix(1_700_000_000, 0)
	s := &punchState{
		calls: map[string]*call{
			"c1": {room: "room-call", expires: now.Add(time.Minute)},
		},
		hosts: map[string]hostPoll{
			"room-active":  {until: now.Add(time.Minute)},
			"room-expired": {until: now.Add(-time.Second)},
		},
		hostWake: map[string]chan struct{}{
			"room-active":  make(chan struct{}),
			"room-expired": make(chan struct{}),
			"room-call":    make(chan struct{}),
			"room-orphan":  make(chan struct{}),
		},
	}
	s.Lock()
	s.pruneLocked(now)
	s.Unlock()

	if _, ok := s.hostWake["room-active"]; !ok {
		t.Fatal("active host wake channel was pruned")
	}
	if _, ok := s.hostWake["room-call"]; !ok {
		t.Fatal("wake channel for room with active call was pruned")
	}
	if _, ok := s.hostWake["room-expired"]; ok {
		t.Fatal("expired host wake channel was not pruned")
	}
	if _, ok := s.hostWake["room-orphan"]; ok {
		t.Fatal("orphan host wake channel was not pruned")
	}
}

func TestV3SignalPreservesEssentialEventsAndRateLimits(t *testing.T) {
	now := time.Now()
	d := &directory{rooms: map[string]entry{}, now: func() time.Time { return now }}
	punches.Lock()
	punches.calls = map[string]*call{}
	punches.hosts = map[string]hostPoll{}
	punches.hostWake = map[string]chan struct{}{}
	punches.Unlock()

	id := strings.Repeat("a", 32)
	c := &call{
		room:    strings.Repeat("b", 64),
		expires: now.Add(time.Minute),
		tickets: [2]string{strings.Repeat("1", 64), strings.Repeat("2", 64)},
	}
	punches.Lock()
	punches.calls[id] = c
	punches.Unlock()

	send := func(payload string) int {
		body, _ := json.Marshal(map[string]any{"id": id, "payload": json.RawMessage(payload)})
		r := httptest.NewRequest("POST", prefix+"v3/signal", bytes.NewReader(body))
		r.RemoteAddr = "127.0.0.1:12345"
		w := httptest.NewRecorder()
		punches.serveV3(w, r, c.tickets[0], d)
		return w.Code
	}

	if code := send(`{"type":"offer","sdp":"v=0..."}`); code != 200 {
		t.Fatalf("essential offer failed with %d", code)
	}
	if code := send(`{"v":3,"type":"hello","seq":2}`); code != 200 {
		t.Fatalf("essential hello failed with %d", code)
	}
	if code := send(`{"v":3,"type":"stage_sync","seq":3}`); code != 200 {
		t.Fatalf("essential stage_sync failed with %d", code)
	}
	for i := 0; i < maxV3Events+4; i++ {
		if code := send(`{"type":"candidate","cand":"x"}`); code != 200 {
			t.Fatalf("candidate %d failed with %d", i, code)
		}
	}
	punches.Lock()
	qLen := len(c.v3Events[0])
	var hasOffer, hasHello, hasStageSync bool
	for _, ev := range c.v3Events[0] {
		s := string(ev.Payload)
		if strings.Contains(s, `"type":"offer"`) {
			hasOffer = true
		}
		if strings.Contains(s, `"type":"hello"`) {
			hasHello = true
		}
		if strings.Contains(s, `"type":"stage_sync"`) {
			hasStageSync = true
		}
	}
	punches.Unlock()
	if qLen != maxV3Events || !hasOffer || !hasHello || !hasStageSync {
		t.Fatalf("essential v3 events were evicted: len=%d offer=%v hello=%v stage_sync=%v", qLen, hasOffer, hasHello, hasStageSync)
	}

	// Exceed v3SignalMaxPerWindow -> must get 429
	got429 := false
	for i := 0; i < v3SignalMaxPerWindow; i++ {
		if send(`{"type":"candidate","cand":"flood"}`) == 429 {
			got429 = true
			break
		}
	}
	if !got429 {
		t.Fatal("expected 429 rate limit on v3/signal flood")
	}
}

func TestIsEssentialSignalEventIncludesV3Events(t *testing.T) {
	for _, payload := range []string{
		`{"type":"hello"}`,
		`{"type":"HELLO"}`,
		`{"type":"stage_sync"}`,
		`{"kind":"stage_sync"}`,
		`{"action":"hello"}`,
		`{"type":"offer"}`,
	} {
		if !isEssentialSignalEvent(json.RawMessage(payload)) {
			t.Fatalf("expected %s to be essential", payload)
		}
	}
	for _, payload := range []string{
		`{"type":"candidates"}`,
		`{"type":"candidate"}`,
		`{"type":"punch_report"}`,
		`{}`,
	} {
		if isEssentialSignalEvent(json.RawMessage(payload)) {
			t.Fatalf("expected %s to be non-essential", payload)
		}
	}
}

func TestV2OpenStructured400Errors(t *testing.T) {
	now := time.Now()
	room := strings.Repeat("a", 64)
	until := now.Add(time.Minute)
	state := punchState{calls: map[string]*call{}, hosts: map[string]hostPoll{room: {until: until}}}
	d := directory{now: func() time.Time { return now }, rooms: map[string]entry{room: {until: until}}}
	server := httptest.NewTLSServer(nil)
	defer server.Close()
	validCertB64 := base64.StdEncoding.EncodeToString(server.Certificate().Raw)

	base := offer{
		ID:        strings.Repeat("d", 32),
		Time:      now.Unix(),
		Cert:      validCertB64,
		Signature: "signed",
		Wrapped:   "wrapped",
	}

	cases := []struct {
		name      string
		mutate    func(*offer)
		wantErr   string
		wantDir   string
		checkTime bool
	}{
		{
			name:    "invalid_session_id",
			mutate:  func(o *offer) { o.ID = "bad-id" },
			wantErr: "invalid_session_id",
		},
		{
			name:      "clock_skew_behind",
			mutate:    func(o *offer) { o.Time = now.Unix() - 120 },
			wantErr:   "clock_skew",
			wantDir:   "behind",
			checkTime: true,
		},
		{
			name:      "clock_skew_ahead",
			mutate:    func(o *offer) { o.Time = now.Unix() + 120 },
			wantErr:   "clock_skew",
			wantDir:   "ahead",
			checkTime: true,
		},
		{
			name:    "wrapped_too_large",
			mutate:  func(o *offer) { o.Wrapped = strings.Repeat("w", 769) },
			wantErr: "wrapped_too_large",
		},
		{
			name:    "signature_too_large",
			mutate:  func(o *offer) { o.Signature = strings.Repeat("s", 769) },
			wantErr: "signature_too_large",
		},
		{
			name:    "invalid_cert",
			mutate:  func(o *offer) { o.Cert = "not-a-valid-cert" },
			wantErr: "invalid_cert",
		},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			o := base
			tc.mutate(&o)
			body, _ := json.Marshal(o)
			req := httptest.NewRequest("POST", prefix+"v2/open", bytes.NewReader(body))
			w := httptest.NewRecorder()
			state.serve(w, req, room, &d)
			if w.Code != 400 {
				t.Fatalf("status=%d, want 400 (body=%s)", w.Code, w.Body.String())
			}
			var got map[string]any
			if err := json.Unmarshal(w.Body.Bytes(), &got); err != nil {
				t.Fatalf("expected JSON body, got %q: %v", w.Body.String(), err)
			}
			if got["error"] != tc.wantErr {
				t.Fatalf("error=%v, want %q", got["error"], tc.wantErr)
			}
			if tc.wantDir != "" && got["direction"] != tc.wantDir {
				t.Fatalf("direction=%v, want %q", got["direction"], tc.wantDir)
			}
			if tc.checkTime {
				st, ok := got["serverTime"].(float64)
				if !ok || int64(st) != now.Unix() {
					t.Fatalf("serverTime=%v, want %d", got["serverTime"], now.Unix())
				}
			}
		})
	}
}
