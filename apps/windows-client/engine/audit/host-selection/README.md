# Windows paired Host lookup

Patch 0026 connects the normal Qt CLI seeker and address list to the Rust core. The address selector keeps the first nonempty exact host/port combination and retains Qt's UTF-16 and interface-scope semantics. A unique pinned target follows its saved UUID when the address changes. A different UUID at the old address cannot satisfy that search. Qt performs the actual polling, mDNS, wake, TLS checks and connection establishment.

A first-address or UUID match gives the already scheduled paired poll a head start. A single-shot timer schedules the manual lookup after at most 250 ms of event-loop time if the seeker is still active. Other matches, ambiguous records and unknown hosts start the manual lookup immediately. A successful search cancels the pending manual lookup.

## Differential and policy coverage

The driver extracts the real Qt C++ address selection and matching methods from commit f786e94c7b2f943e24e65d7d74deb539b827fc84, records them with RustAnything 5.0.2, then applies the Windows patch chain through 0026 and recompiles the same driver with the Rust FFI. It uses the Qt 6.7.3 QString and NvAddress implementations in both processes. All 64 cases matched in their full ordered address outputs and match result. They cover four combinations of active, local, remote, IPv6 and manual addresses, Unicode names, UUIDs, alternate ports, IPv6 interface scopes and IPv4-mapped IPv6 addresses.

The portable Rust unit tests separately exercise the changed acceptance rules, including a reused address, an offline host, a UUID with a changed address, unknown and ambiguous matches, and which cases qualify for the timer. They check the decisions directly. The six live trials exercised the readily available paired host.

~~~powershell
python verify.py --source <moonlight-qt> --qt <Qt-6.7.3-msvc2019_64> --vcvars <vcvarsall.bat> --rustc <rustc.exe> --rust-anything <rust-anything.exe> --out <scratch>
~~~

## Windows Sandbox playback

Suite 0.2.185.78, Host UI 0.2.253, and the same installed Rust Host served three alternating pairs of runs. The two Qt binaries used equivalent runtime copies and the original paired client identity. Each trial received H.264 at 1280×720, positively sampled two consecutive desktop colors in its SDL window, closed that window normally, and verified the idle Host through its authenticated management endpoint. All six client processes exited with code zero. A preflight and one discarded attempt encountered a Sandbox credential picker over the source marker. The fixture dismissed the picker without granting a credential and required both colors before timing a close.

| Receiver | Host search ms | First positive presentation telemetry ms | Closing to window gone ms | Closing to authenticated idle ms | Closing to process exit ms |
| --- | --- | --- | --- | --- | --- |
| .60 | 905 / 814 / 849 | 5837 / 5569 / 6650 | 88 / 73 / 56 | 348 / 455 / 396 | 522 / 578 / 555 |
| .61 candidate, 0026 + 0027 | 817 / 820 / 793 | 5708 / 5618 / 5865 | 64 / 57 / 62 | 448 / 367 / 470 | 568 / 557 / 568 |

Host search is the receiver's computer_seek_begin to computer_found interval. On all three candidate runs the trace recorded pinned_host_poll_first and the seeker completed before dispatch of the additional manual probe. The first-presentation column includes the telemetry sampling delay. Close timings use the test's 20 ms polling interval plus the duration of authenticated requests. Three guest loopback samples describe these trials only.

The candidate PE SHA-256 was 9D0020F0CB54A43632626CE93C8717D8465C1415CBCC0533246D509B78223A0B. A separate original-pair run with Host 021d0b2 and that receiver also rendered both colors, read 30.362 FPS, and exited with code zero. That independent profile reached its first verified color after 3772 ms and the next after 220 ms. From window close, the SDL window disappeared after 98 ms, the same Host reported idle through its public serverinfo after 284 ms, and Qt exited after 441 ms.
