package main

import (
	"context"
	"crypto/rand"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"strings"
	"sync"
	"time"
	"unicode/utf8"

	"github.com/pion/interceptor"
	"github.com/pion/webrtc/v4"
	"github.com/pion/webrtc/v4/pkg/media"
)

var voiceCodec = webrtc.RTPCodecCapability{MimeType: webrtc.MimeTypePCMU, ClockRate: 8000}

func presentationAPI(settings webrtc.SettingEngine) (*webrtc.API, error) {
	engine := &webrtc.MediaEngine{}
	if err := engine.RegisterCodec(webrtc.RTPCodecParameters{RTPCodecCapability: voiceCodec, PayloadType: 0}, webrtc.RTPCodecTypeAudio); err != nil {
		return nil, err
	}
	registry := &interceptor.Registry{}
	if err := webrtc.RegisterDefaultInterceptors(engine, registry); err != nil {
		return nil, err
	}
	return webrtc.NewAPI(webrtc.WithSettingEngine(settings), webrtc.WithMediaEngine(engine), webrtc.WithInterceptorRegistry(registry)), nil
}

type presentationSession struct {
	mu          sync.Mutex
	input       presentationInput
	channel     *webrtc.DataChannel
	track       *webrtc.TrackLocalStaticSample
	request     string
	grant       string
	lastChat    time.Time
	lastRequest time.Time
}

type presentationInput interface {
	handle([]byte)
	release()
}

func newPresentationSession(ctx context.Context, pc *webrtc.PeerConnection, input presentationInput) (*presentationSession, error) {
	track, err := webrtc.NewTrackLocalStaticSample(voiceCodec, "voice", "piulink")
	if err != nil {
		return nil, err
	}
	sender, err := pc.AddTrack(track)
	if err != nil {
		return nil, err
	}
	go func() {
		buffer := make([]byte, 1500)
		for {
			if _, _, err := sender.Read(buffer); err != nil {
				return
			}
		}
	}()
	pc.OnTrack(func(remote *webrtc.TrackRemote, _ *webrtc.RTPReceiver) {
		if remote.Codec().MimeType != webrtc.MimeTypePCMU {
			return
		}
		for ctx.Err() == nil {
			packet, _, err := remote.ReadRTP()
			if err != nil {
				return
			}
			if len(packet.Payload) > 0 && len(packet.Payload) <= 480 {
				notify("voice", base64.StdEncoding.EncodeToString(packet.Payload))
			}
		}
	})
	return &presentationSession{input: input, track: track}, nil
}

func (s *presentationSession) send(kind, value string) {
	if s.channel != nil {
		data, _ := json.Marshal(map[string]string{"kind": kind, "value": value})
		_ = s.channel.SendText(string(data))
	}
}

func (s *presentationSession) open(dc *webrtc.DataChannel) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.channel = dc
	s.send("control", "")
}

func (s *presentationSession) setControl(grant string) {
	s.grant, s.request = grant, ""
	s.input.release()
	s.send("control", grant)
	state := "view"
	if grant != "" {
		state = "granted"
	}
	notify("control", state)
}

func (s *presentationSession) disconnected() {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.setControl("")
}

func validChat(text string) bool {
	return strings.TrimSpace(text) != "" && utf8.RuneCountInString(text) <= 256
}

func (s *presentationSession) receive(data []byte) {
	var message struct{ Type, Text, Grant string }
	if json.Unmarshal(data, &message) != nil {
		return
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	switch message.Type {
	case "chat":
		if validChat(message.Text) && time.Since(s.lastChat) >= 250*time.Millisecond {
			s.lastChat = time.Now()
			notify("chat", message.Text)
		}
	case "request-control":
		if s.request == "" && s.grant == "" && time.Since(s.lastRequest) >= 3*time.Second {
			var token [16]byte
			if _, err := rand.Read(token[:]); err == nil {
				s.request, s.lastRequest = hex.EncodeToString(token[:]), time.Now()
				notify("control-request", s.request)
				return
			}
		}
		if s.request == "" && s.grant == "" {
			s.send("control", "")
		}
	default:
		if s.grant != "" && s.grant == message.Grant {
			s.input.handle(data)
		}
	}
}

func (s *presentationSession) command(command decision) {
	s.mu.Lock()
	defer s.mu.Unlock()
	switch command.Type {
	case "chat":
		if validChat(command.Text) {
			s.send("chat", command.Text)
		}
	case "control":
		if command.ID != "" && command.ID != s.request {
			return
		}
		if command.Allow {
			if s.request == "" || command.ID != s.request {
				return
			}
			var token [16]byte
			if _, err := rand.Read(token[:]); err == nil {
				s.setControl(hex.EncodeToString(token[:]))
				return
			}
		}
		s.setControl("")
	}
}

func (s *presentationSession) voice(audio []byte) {
	if len(audio) > 0 && len(audio) <= 480 {
		_ = s.track.WriteSample(media.Sample{Data: audio, Duration: time.Duration(len(audio)) * time.Second / 8000})
	}
}
