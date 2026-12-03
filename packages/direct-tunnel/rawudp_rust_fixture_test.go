package tunnel

import (
	"bytes"
	"context"
	"encoding/hex"
	"fmt"
	"net"
	"os"
	"os/exec"
	"reflect"
	"strings"
	"testing"
)

const rustWireFixtureKey = "0123456789abcdef0123456789abcdef"
const rustWireFixtureLease = "rust-go-raw-v1-fixture"

var rustWireFixturePorts = []uint16{47998, 48000}

type rawFixtureRecorder struct {
	net.Conn
	packets [][]byte
}

func (c *rawFixtureRecorder) Write(data []byte) (int, error) {
	c.packets = append(c.packets, bytes.Clone(data))
	return len(data), nil
}

func runRustRawFixture(t *testing.T, program, action string, role Role, lines []string) []string {
	t.Helper()
	command := exec.Command(program, action, string(role))
	command.Stdin = strings.NewReader(strings.Join(lines, "\n") + "\n")
	output, err := command.CombinedOutput()
	if err != nil {
		t.Fatalf("Rust %s %s: %v\n%s", action, role, err, output)
	}
	return strings.Split(strings.ReplaceAll(strings.TrimSpace(string(output)), "\r\n", "\n"), "\n")
}

func TestRustRawUDPPeerInteroperability(t *testing.T) {
	program := os.Getenv("PIULINK_RUST_RAW_FIXTURE")
	if program == "" {
		t.Skip("Build the Rust raw UDP wire_fixture example and set PIULINK_RUST_RAW_FIXTURE")
	}

	for _, role := range []Role{RoleSource, RoleHost} {
		t.Run(string(role), func(t *testing.T) {
			peer := RoleHost
			if role == RoleHost {
				peer = RoleSource
			}
			var recorder rawFixtureRecorder
			sender, err := newRawTunnel(context.Background(), &iceSocket{Conn: &recorder},
				[]byte(rustWireFixtureKey), rustWireFixtureLease, role, rustWireFixturePorts)
			if err != nil {
				t.Fatal(err)
			}
			defer sender.close()

			type datagram struct {
				port uint16
				data []byte
			}
			messages := []datagram{
				{47998, []byte("authenticated audio packet")},
				{48000, nil},
				{48000, bytes.Repeat([]byte{0, 0xff, 0x39, 0x77, 0xa1, 0x42, 0x55}, 9359)[:65507]},
			}
			var input, goFrames []string
			for _, message := range messages {
				input = append(input, fmt.Sprintf("%d:%x", message.port, message.data))
				if err = sender.send(message.port, message.data); err != nil {
					t.Fatal(err)
				}
			}
			for _, frame := range recorder.packets {
				goFrames = append(goFrames, hex.EncodeToString(frame))
			}
			rustFrames := runRustRawFixture(t, program, "encode", role, input)
			if !reflect.DeepEqual(goFrames, rustFrames) {
				t.Fatalf("Go and Rust emitted different wire bytes in the %s direction", role)
			}

			tampered := bytes.Clone(recorder.packets[0])
			tampered[len(tampered)-1] ^= 1
			incomingGo := []string{hex.EncodeToString(tampered), goFrames[0], goFrames[0], goFrames[1]}
			incomingRust := []string{hex.EncodeToString(tampered), rustFrames[0], rustFrames[0], rustFrames[1]}
			expected := []string{"reject", input[0], "reject", "pending"}
			for i := len(goFrames) - 1; i >= 2; i-- {
				incomingGo = append(incomingGo, goFrames[i])
				incomingRust = append(incomingRust, rustFrames[i])
				if i == 2 {
					expected = append(expected, input[2])
				} else {
					expected = append(expected, "pending")
				}
			}
			if got := runRustRawFixture(t, program, "decode", peer, incomingGo); !reflect.DeepEqual(got, expected) {
				t.Fatalf("Rust failed to authenticate, reject, or reassemble Go packets in the %s direction", role)
			}
			receiver, err := newRawTunnel(context.Background(), &iceSocket{},
				[]byte(rustWireFixtureKey), rustWireFixtureLease, peer, rustWireFixturePorts)
			if err != nil {
				t.Fatal(err)
			}
			defer receiver.close()
			for i, encoded := range incomingRust {
				packet, err := hex.DecodeString(encoded)
				if err != nil {
					t.Fatal(err)
				}
				port, payload, accepted := receiver.openPacket(packet)
				got := "reject"
				if accepted {
					got = "pending"
					if payload != nil {
						got = fmt.Sprintf("%d:%x", port, payload)
					}
				}
				if got != expected[i] {
					t.Fatalf("Go failed to authenticate, reject, or reassemble Rust packet %d in the %s direction", i, role)
				}
			}
		})
	}
}
