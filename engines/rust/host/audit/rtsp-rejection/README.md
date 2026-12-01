# Encrypted RTSP record rejection

The pinned Sunshine source is `work/tablet-rust-host-reconnect/sunshine-pin/src/rtsp.cpp`.
Its encrypted-header handler sends an encrypted `400 BAD REQUEST` for an
incomplete header, an unencrypted record, a payload that exceeds its 2,048-byte message buffer,
or an incomplete/authentication-failing body, then closes that TCP connection (source lines
133–166 and 187–202). The handler passes a sequence of zero and no options to the
pinned C serializer. It emits the status line and terminating blank line.
The receive buffer is declared as `std::array<char, 2048>` at line 393.

The Rust session now sends the same encrypted error before dropping a rejected socket. The current
Rust implementation's 65,536-byte payload limit is preserved until the published clients' maximum
ANNOUNCE size has been measured against Sunshine's stricter 2,048-byte buffer. Error replies use
the existing response encryption key and next server response sequence; there is no plaintext
fallback. The normal request reader now uses one two-second deadline across header and body reads,
so repeated partial reads cannot extend the wait by restarting the per-read timeout.

The production-path loopback tests in `src/session.rs` cover an EOF before any header bytes, a
short header, a payload above Rust's retained limit, an invalid authentication tag, an idle peer,
and a client that drips header bytes. The first five receive a decryptable `400` with sequence 1
and exact response text where the client has the session key. The drip test confirms the total
deadline fires within one second with a 200 ms test deadline. An encrypted record within the
current Rust payload limit is also accepted. The production accept loop is tested by negotiating
on the same session immediately after a rejected connection. Existing RTSP rejection tests confirm a bad client
key still receives a response encrypted under the Host's session key, which that client cannot
authenticate.

The production accept-loop test also sends a valid encrypted record with an invalid RTSP
content length. The same encrypted error was returned before a subsequent valid setup.

Run the focused Windows Host tests from the repository root:

```powershell
& 'C:\Users\15227\.cargo\bin\cargo.exe' test --manifest-path engines/rust/host/Cargo.toml session::tests:: --locked
```

RustAnything matched every plaintext response byte against Sunshine's pinned C serializer for
this status and empty options. Loopback tests cover socket closure and encrypted framing. A
direct differential run of the original C++ socket remains open, along with the strict
2,048-byte cap comparison for the shipped Client's maximum ANNOUNCE.

## Session ping timeout

The Rust Host now reads the Sunshine-compatible `ping_timeout` setting in milliseconds at
startup. Omission and `-1` use 10 seconds. Malformed numbers fall back to that default.
The RTSP negotiation, initial audio cookie and active media session have separate deadlines.
The active session renews its deadline on authenticated control traffic or a valid video cookie.
App startup and IPC waits have separate timeouts.

One RustAnything replay matched eight configurations and their deadline checks against the
pinned source, including the default, sentinel, zero, maximum and out-of-range values.
Strict parsing intentionally treats `x` as invalid. Sunshine's byte accumulator interpreted
that input as 72 ms.

With an isolated Host configured for 2,500 ms, the original Windows pairing obtained a launch
lease and then opened a TCP connection without sending a complete encrypted RTSP request. The
Host returned to idle after 2,585 ms. The same pairing immediately opened a complete encrypted
HEVC 720p60 session. It rendered at 60.0 FPS, decoded both stereo markers and returned to idle
after disconnect.

## RTSP SETUP target compatibility

The standalone Windows Host and the modified Sunshine wire adapter share the channel
selector. The pinned Sunshine handler reads the channel after the first equals sign up
to the first slash following it. The old standalone Host required the literal
`streamid=` prefix and returned 404 for a supported channel under another prefix.

`verify-setup.py` extracts the original selector from `src/rtsp.cpp`. RustAnything
recorded and matched all 42 combinations of prefix, channel and suffix. The Rust
selector also rejects three targets without an equals sign. Those three run only
against Rust because the pinned C++ code advances an end iterator for those inputs.
Run the script with `--source`, `--cxx`, `--rustc`, `--rust-anything` and `--output`.

The encrypted loopback test
`negotiated_rtsp_session_reports_capabilities_and_recovers_from_a_rejected_offer`
sent four invalid SETUP targets, then both ordinary and URI-form targets for audio,
video and control. It checked each assigned port, session and ping or connect identifier
before ANNOUNCE and PLAY succeeded in the same session.

## Encrypted record header

The TCP reader and the authenticated record decoder now call the same function
to read the encryption flag and the 31-bit payload length. The TCP reader checks
its configured size limit before reading the body. In `../verify-wire-utilities.py`,
RustAnything compares the compiled pinned C++ header accessors with that production
Rust function for 13 lengths, each with the encryption flag set and clear. All 26
cases matched, including zero, byte boundaries and the largest 31-bit value. These
cases test the field interpretation without allocating a message of the declared size.
