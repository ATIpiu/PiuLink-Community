# Android control-stream shutdown

The normal Android native stopControlStream entry point calls pl_android_control_stop in the Rust wire archive. Rust orders thread interruption, joins, the optional RFI worker and transport release. The C adapter wakes the original queues and event, manages native handles and passes the original 2,000 ms drain limit to ENet so final input can reach the host.

RustAnything 5.0.2 recorded the original function from PiuLink commit b7c8f995c8a336672adc393989783d1964e0f234. All 24 replays produced the same callback trace, API arguments, return value and final handles. Cases combine an absent ENet host, host only, or host with peer, TCP present/absent, and RFI enabled/disabled. Each combination also tests changing RFI state at the final regular worker join.

Run verify.py from an MSVC x64 developer shell with --rustc, --rust-anything and --output. It builds the original C and the production Rust/C adapter as separate executables. Native resource operations are recorded by a fixture, so replay does not measure device shutdown latency.

The Gradle :app:externalNativeBuildNonRootRelease task built arm64-v8a, armeabi-v7a, x86 and x86_64. NDK llvm-nm found the unresolved pl_android_control_stop call in each ControlStream.o and its local text definition in each linked libmoonlight-core.so. The test built native libraries only. Installed-client testing remains a separate acceptance step.
