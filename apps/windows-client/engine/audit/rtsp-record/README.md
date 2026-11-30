# Windows client RTSP records

The Windows receiver shares the Rust Host's AES-GCM record implementation. Rust seals the request, advances the outgoing 32-bit sequence, writes the header, validates each reply's declared length and direction, and authenticates the tag before the RTSP parser receives the body. Valid replies are decrypted in the TCP receive buffer. The native adapter keeps the plaintext path for hosts that negotiate it and retains the existing diagnostic messages.

```powershell
# Run from an x64 MSVC developer command prompt with the MinGW OpenSSL compiler available.
python verify.py --source $pinnedQt --cc $gcc --cargo $cargo --rust-anything $rustAnythingExe --output $outputDir
```

RustAnything replayed 195 cases against the original pinned Moonlight C and OpenSSL record functions. The comparison checks complete outbound bytes, decoded bytes, the sequence after sealing, parser calls, and rejection diagnostics. It covers the sequence byte boundaries, the last usable outgoing sequence, plaintext records, allocation or serialization failure, both nonce directions, wrong keys, modified headers and tags, truncated packets, trailing data, and parser failure after decryption.

The Windows binding also rejects outgoing sequence wraparound and refuses an empty encrypted record. These intentional changes have separate assertions.

The 6.1.0-piulink.27 Windows receiver used its existing pairing against an isolated Rust Host. The Host damaged one tag on the first encrypted ANNOUNCE response. The receiver reported the authentication failure and cleaned up before video started. The same pairing then opened the desktop twice, at 59.4 and 60.0 rendered FPS. The first successful session also displayed four matching black and white transitions in the Windows receiver window. Both sessions disconnected cleanly. The .26 control matched the rejection and recovery behavior. The fault injection ran only in the isolated Host build.
