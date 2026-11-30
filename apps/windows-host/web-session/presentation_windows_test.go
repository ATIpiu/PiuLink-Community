package main

import (
	"bytes"
	"context"
	"fmt"
	"testing"
	"time"

	"github.com/pion/webrtc/v4"
)

type testPresentationInput struct{ applied, released int }

func (i *testPresentationInput) handle(_ []byte) { i.applied++ }
func (i *testPresentationInput) release()        { i.released++ }

func TestPresentationInputRequiresCurrentOwnerGrant(t *testing.T) {
	input := new(testPresentationInput)
	session := presentationSession{input: input}
	sendInput := func(grant string) {
		session.receive(fmt.Appendf(nil, `{"type":"keydown","code":"KeyA","grant":%q}`, grant))
	}
	sendInput("")
	session.receive([]byte(`{"type":"request-control"}`))
	sendInput("")
	session.command(decision{Type: "control", ID: "wrong-request", Allow: true})
	if input.applied != 0 || session.grant != "" || session.request == "" {
		t.Fatal("viewer input or mismatched approval went through")
	}
	session.command(decision{Type: "control", ID: session.request, Allow: true})
	grant := session.grant
	if grant == "" {
		t.Fatal("matching local approval did not grant control")
	}
	sendInput("")
	sendInput(grant)
	session.receive([]byte(`{"type":"chat","text":"不会打到主机"}`))
	session.command(decision{Type: "control"})
	sendInput(grant)
	if input.applied != 1 || input.released != 2 || session.grant != "" {
		t.Fatal("chat or input escaped the control gate, or held input was not released")
	}
}

func TestPresentationTransportsVoiceOverWebRTC(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	var settings webrtc.SettingEngine
	settings.SetIncludeLoopbackCandidate(true)
	api, err := presentationAPI(settings)
	must := func(err error) {
		t.Helper()
		if err != nil {
			t.Fatal(err)
		}
	}
	must(err)
	host, err := api.NewPeerConnection(webrtc.Configuration{})
	must(err)
	defer host.Close()
	viewer, err := webrtc.NewPeerConnection(webrtc.Configuration{})
	must(err)
	defer viewer.Close()
	stage, err := newPresentationSession(ctx, host, new(testPresentationInput))
	must(err)
	mic, err := webrtc.NewTrackLocalStaticSample(voiceCodec, "mic", "viewer")
	must(err)
	_, err = viewer.AddTransceiverFromTrack(mic)
	must(err)
	_, err = viewer.CreateDataChannel("desktop", nil)
	must(err)
	gotVoice := make(chan []byte, 1)
	viewer.OnTrack(func(track *webrtc.TrackRemote, _ *webrtc.RTPReceiver) {
		packet, _, err := track.ReadRTP()
		if err == nil {
			gotVoice <- packet.Payload
		}
	})
	gather := func(pc *webrtc.PeerConnection, description webrtc.SessionDescription) {
		done := webrtc.GatheringCompletePromise(pc)
		must(pc.SetLocalDescription(description))
		select {
		case <-done:
		case <-ctx.Done():
			t.Fatal("ICE gathering timed out")
		}
	}
	offer, err := viewer.CreateOffer(nil)
	must(err)
	gather(viewer, offer)
	must(host.SetRemoteDescription(*viewer.LocalDescription()))
	answer, err := host.CreateAnswer(nil)
	must(err)
	gather(host, answer)
	must(viewer.SetRemoteDescription(*host.LocalDescription()))
	audio := bytes.Repeat([]byte{0x42}, 160)
	ticker := time.NewTicker(20 * time.Millisecond)
	defer ticker.Stop()
	for {
		select {
		case <-ctx.Done():
			t.Fatal("viewer did not receive a voice packet")
		case <-ticker.C:
			stage.voice(audio)
		case packet := <-gotVoice:
			if !bytes.Equal(packet, audio) {
				t.Fatal("voice sample changed after WebRTC transport")
			}
			return
		}
	}
}
