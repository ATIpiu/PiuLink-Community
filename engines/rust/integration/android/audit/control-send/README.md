# Android ENet control sender

The Android production control sender calls Rust after successfully queueing the last
packet in a batch. Rust services ENet immediately. A reliable packet can yield the
lock up to ten times for one millisecond each. An acknowledgement, a freed packet,
a disconnect or a service failure ends the wait. Native code owns the ENet packet,
lock and free callback.

`verify.py` extracts the actual service block from the Android client's commit
`8114d079345d` and compares it to the production C adapter and Rust implementation.
RustAnything matched 51 traces, including the queue and batch gates, unreliable
sends, service failure, and acknowledgement during an unlocked wait. The callbacks
check lock state and the ordering of service, sleep and packet inspection. The four
nonRootRelease ABIs have a reference to `pl_android_control_service_send` in
`ControlStream.o` and a definition in the linked receiver library.

`build-device.py` builds a standalone Android test of the private production
`sendMessageEnet` entry point from the same source, NDK objects and Rust archive.
On the physical M367FC (arm64) and the x86_64 emulator, two real ENet hosts
connected over loopback. Each received four encrypted control records. The receiver
checked the channel, reliability flag, authentication, sequence and payload for an
unreliable send, a reliable send, channel fallback and a batched send followed by
the normal input flush. The temporary executables were removed after the runs.

`test-devices.py` also runs these binaries as separate peers. The emulator dials
the tablet's private Wi-Fi address. The tablet then sends the four records with
a fresh test key; the emulator authenticates and checks each one and confirms
receipt to the tablet. All four reached the emulator over the LAN. The test does
not install an app or change any saved pairing. End-to-end desktop input latency
and picture continuity require a full streaming session.
