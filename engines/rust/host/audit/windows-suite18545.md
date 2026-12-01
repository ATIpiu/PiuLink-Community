# Windows suite 0.2.185.45 installation and playback

The in-place upgrade from suite 0.2.185.44 installed Host 0.2.222 and Windows Client 0.2.73. The suite contains the Rust Host and Windows Qt engine 6.1.0-piulink.14 with Rust frame scheduling. The production activation endpoint and the signed ShareTarget passed package validation. After upgrade, all eight Host pairings, the Host keys and configuration, and the existing Windows client identity and saved hosts matched their pre-upgrade state. The four streaming executables matched the package payload. The Rust service was running with Sunshine absent.

The installed Windows receiver connected twice using its saved pairing and the normal one-time authorization. The QA driver ran on the same Windows machine and used its LAN address. It called the installed device access and preparation libraries and launched the installed Qt receiver. The integrated GUI disallows connecting to the machine that displays it. The installed command-line entry failed at the device authorization step because its display preparation call omits the launch permit. The QA driver requested a permit through the same Host dialog used for a normal temporary grant.

Both Windows sessions presented the four gray levels 40, 180, 90, and 220 at their expected RGB values and restored the original display modes after the receiver stopped. The first-color timings for this test include interactive authorization and instrumentation.

The physical M367FC on PiuLink 0.3.308 connected and reconnected over LAN from its original paired card. Tap-to-render times were 1.411 and 1.058 seconds. The 4K HDR WGC capture displayed eight distinguishable gray levels in both ascending and descending order. The widest within-patch P95–P5 range was one screenshot code. The AV1 HDR moving image produced 861 presentations in 14.34 seconds, averaging 59.97 FPS, with a 25.01 ms P95 interval, a 41.64 ms maximum interval and no interval over 50 ms. The receiver returned to idle after each run.

The tests cover an in-place upgrade and local playback. A new OS boot, public peer-to-peer playback, and physical tablet touch and pen input remain separate acceptance items.
