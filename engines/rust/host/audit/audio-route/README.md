# Windows audio output routing

The Host reads `audio_sink` and `virtual_sink` from the imported profile and uses the paired client’s `localAudioPlayMode` at launch. A resume without this field inherits the preference for the retained application. A supplied value overrides it. With host playback disabled, the preferred virtual adapter is Steam Streaming Speakers. An explicit virtual sink can be identified by endpoint ID, friendly name, device description or adapter name, in that order. When the virtual sink is missing the Host uses the configured physical sink or current Windows default. A missing explicitly requested physical sink ends audio for that session while video and input continue.

Configured virtual sink names accept Sunshine’s encoded form `virtual-(Stereo|Surround 5.1|Surround 7.1)<endpoint-id>`. Endpoint selection uses the case-sensitive ID suffix. Regular names use the existing field matching. RustAnything replayed 25 names against Sunshine’s pinned parser, including empty suffixes and case mismatches. Three Rust unit tests also cover parsing and endpoint selection. The negotiated stream channel count determines the Windows format candidates. In a paired stereo session using the encoded Steam endpoint ID, all three Windows audio roles selected that endpoint, both receiver test tones decoded in their intended channels, and disconnect restored the original roles and format.

For virtual output, Rust selects 48 kHz formats for 2, 6 or 8 channels at the current device’s valid bit depth. A session saves the output for the console, multimedia and communications roles and the prior virtual device format before modifying Windows. The per-user file lock protects the journal across Host profiles. Disconnect restores the session’s changes. The next Host startup can also recover after process termination. Roles that the user independently redirected are preserved.

## Differential replay

On Windows, build the oracle with the modified `.21-device-access` Sunshine sources. The fixture compiles the original `audio.cpp` sink selection and `platform/windows/audio.cpp` WAVEFORMATEXTENSIBLE constructors. The Rust driver compiles the same selection and format code used in the running Host. The 192 cases compare selected endpoint and the bytes of each proposed format in order, including an unsupported bit depth. Windows COM calls, endpoint enumeration and restoration are exercised separately on the machine.

```powershell
python verify.py --source PATCHED_SUNSHINE --cxx G++.EXE --cargo CARGO.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
```

## Speaker and recovery checks

The paired Windows receiver used the SDL disk renderer to capture decoded 48 kHz float samples. In the remote-playback sessions all three Windows roles pointed to Steam Streaming Speakers while connected. In separate trials, host playback used the original speakers, a missing virtual sink fell back to the original speakers, and an explicitly selected sink took precedence for host playback. With an unavailable explicit physical sink, the desktop and F15 still worked and the receiver got no audio packets.

The player below writes one frequency at a time on its designated channel. The verifier checks marker order, duration and channel separation. During a real session, run the player with the negotiated virtual device active and pass the receiver’s raw float output to the verifier after disconnect. This fixture uses the NAudio assemblies installed with the Windows Host and Python with NumPy.

```powershell
python speaker_probe.py write speakers.wav --channels 8
./play-speakers.ps1 -File speakers.wav
python speaker_probe.py verify rx.raw --channels 8
```

The Windows receiver decoded all six 5.1 markers and all eight 7.1 markers in the intended positions. For 7.1 the Host process was deliberately terminated while the virtual output was selected. Starting the next Host recovered the three original roles and the exact saved format bytes. In a separate 5.1 session, a manual change to the communications output survived disconnect, and the other roles and virtual format returned to their original values. These checks used the virtual adapter. Physical surround speakers remain untested. The [installed service stop checks](../service-stop/README.md) verified restoration while the service remained stopped.
