# Windows suite 0.2.185.46 upgrade and service acceptance

The local development suite upgraded 0.2.185.45 in place on the physical Windows Host. The registered versions are suite 0.2.185.46, Host 0.2.223 and Client 0.2.74. The suite carries the Rust Host at the configuration and restart revision and Windows Qt engine 6.1.0-piulink.22. The offline bundle passed the embedded-engine, service registration and signed ShareTarget checks. The bundle SHA-256 is `79d9da2289993b4e4eacb2fb3d6adfc299ba6b9e6963956b57ead8365928484c`.

All eight pairings remained. The Host certificate, key, state, options and application catalog matched the pre-upgrade state. The Windows client identity and saved Hosts also matched. The four installed streaming executable checks passed. The suite finished without requiring an OS restart. The installed service is `PiuLinkRustStream`. The Sunshine service and executable were absent.

The native Windows management library submitted an authenticated restart to the installed service's worker. The service PID stayed the same, the worker PID changed, and the new worker answered the configuration and idle probes in 1.268 seconds. The identity and profile matched across the restart.

The installed Windows receiver used its saved pairing and a local test helper that requests an ordinary one-time grant. After approval, it received its first video packet 200 ms after starting the packet wait and repeatedly reported HEVC decoding. Both display-route trials returned to idle. The receiver-window gray patch checks remained inconclusive. The desktop contained a Windows security picker, and the same-machine test could not establish unobstructed receiver sample points. A separate Windows receiver or a cleared test desktop is still needed for visible pixel acceptance.

The physical M367FC used its original paired card on the LAN with Android 0.3.312 / 332. It presented the desktop after 1.252 seconds in the final grayscale trial and 2.229 seconds in the moving-photo trial. WGC 4K HDR output preserved all eight gray levels in two unobstructed strips, in both ascending and descending order. The within-patch P95–P5 spread was at most one code in those strips. The dark and bright end levels stayed distinct. Windows also showed a security-picker overlay over the center of the source, and the tablet reproduced it. The center and bottom samples are retained as diagnostics and are excluded from the uniform-patch comparison.

Moving-photo AV1 HDR playback produced 843 presentations in 14.05 seconds, averaging 59.93 FPS. Frame interval P95 was 25.01 ms and the maximum interval was 33.39 ms, with no interval over 50 ms. Both tablet sessions returned to idle.

The Windows account has automatic sign-in disabled. A new OS boot and a console sign-in remain separate from this service-supervised restart test. Public peer-to-peer performance and long-session quality also remain open.

## Picture quality follow-up

The user confirmed that the previously reported mosaic artifacts and washed-out highlights had cleared in normal use. A fresh LAN check on the installed 0.2.185.46 suite used the original paired M367FC card with Android 0.3.313 / 333. Both sessions presented the desktop without re-pairing, after 1.102 s and 0.981 s from the card tap. Both used WGC with NVENC AV1 Main 10. The second session independently logged the 3840×2160 decoder output and enabled HDR. The client bound its host requests to the direct Wi-Fi network. The automatic Rust service and its worker were running, with zero Sunshine services or processes.

All eight gray steps stayed distinct in both directions, including the two brightest steps. The largest within-patch P95–P5 spread was one screenshot code. The moving-photo test measured 841 presentations over 14.067 s at 59.72 FPS. The P95 interval was 25.02 ms, the longest was 41.68 ms, and no interval exceeded 50 ms. Both sessions returned to zero active streams and no running app. The gray samples measure the captured test region. Long sessions, packet loss and other display or encoder combinations remain separate checks.
