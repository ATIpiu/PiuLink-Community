# Direct tunnel raw UDP wire codec

This Rust crate implements the authenticated datagram used for direct media.
It covers directional key derivation, AES-256-GCM, framing, fragmentation,
replay and reassembly. The shipped Android AAR still uses the Go transport
for rendezvous, ICE, pinned QUIC and media forwarding.

From the parent Go module on Windows, run the cross-language check with:

```powershell
cargo test --locked --manifest-path rust-wire/Cargo.toml
cargo build --locked --manifest-path rust-wire/Cargo.toml --example wire_fixture
$env:PIULINK_RUST_RAW_FIXTURE = (Resolve-Path rust-wire/target/debug/examples/wire_fixture.exe).Path
go test -run '^TestRustRawUDPPeerInteroperability$' -v .
```

On Linux or macOS, set the same variable to the example executable without
the Windows suffix. The test exercises both directions against production Go
framing with byte-by-byte equality and checks replay, tag authentication and
out-of-order reassembly.
