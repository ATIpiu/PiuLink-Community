# Windows control and audio encryption

The Windows streaming receiver seals and opens ENet control records in Rust and decrypts incoming RTP Opus payloads there before calling the decoder. The control code supports the modern directional nonce and the legacy GameStream nonce. The Rust parser validates outer length, authentication tag and inner payload length before returning bytes to the V1 event dispatcher. The outgoing counter rejects wraparound and is reinitialized for a new session. ENet transport and application event dispatch still use the existing Moonlight code.

```powershell
python verify.py --source $pinnedQt --cc $gcc --cargo $cargo --rust-anything $rustAnythingExe --output $outputDir
```

RustAnything matched 171 cases against the original pinned Moonlight control functions and OpenSSL code. The cases compare complete outbound bytes, decoded control events and audio payloads. They include both control nonce formats, sequences around 255 and 256, the largest 32-bit sequence, truncated records, invalid tags, CBC padding and RTP counter carry. A host fixture generates incoming control packets by switching the original encoder's direction marker. Rust unit tests also verify exact input length and that sealing stops at sequence exhaustion.

The Windows x64 6.1.0-piulink.22 receiver connected twice to an isolated Rust Host using the existing Windows pairing. Both sessions displayed the HEVC desktop and delivered F15 from the viewer to Windows. The receiver measured 60.1 and 60.4 rendered FPS and decoded the 719 Hz left and 1193 Hz right test tones from encrypted RTP. The legacy GameStream nonce was checked by replay.
