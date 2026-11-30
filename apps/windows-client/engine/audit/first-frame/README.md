# Windows receiver first-frame timing

The absolute-mouse advisory previously waited 3,500 ms for its toast. The asynchronous connection thread then waited another 1,500 ms before sending the launch or resume request. The Windows build now displays the mouse advisory without waiting and starts the connection thread immediately. Decoder fallback and launch errors still run through their existing paths.

The test used the original Windows pairing against a Rust Host on an isolated loopback port. Every trial launched the bundled receiver with a fresh process and streamed the desktop in a 1280×720, 60 FPS, 8 Mbps HEVC window. The source was a fixed gray chart on the primary monitor. The test timed process launch through the first matching color in the native receiver on the secondary monitor, then checked two more shade transitions, clean disconnect and Host idle.

| Windows receiver | Mouse mode | First verified visible frame | Median |
| --- | --- | --- | --- |
| 6.1.0-piulink.23 | Absolute | 6.972, 7.238, 7.165 s | 7.165 s |
| 6.1.0-piulink.24 | Absolute | 5.259, 3.468, 3.616 s | 3.616 s |
| 6.1.0-piulink.25 | Absolute | 2.059, 1.802, 1.849 s | 1.849 s |
| 6.1.0-piulink.23 | Relative | 3.628 s | 3.628 s |
| 6.1.0-piulink.25 | Relative | 1.849 s | 1.849 s |

The .25 absolute-mouse trials rendered at 60.2 FPS. These timings begin when the receiver process starts. Host approval, display preparation and establishing an Internet route take place before that point.

The .25 receiver also connected through the Windows CLI to the installed Host using its LAN address, original pairing and one-time approval. The receiver recorded HEVC video and 60.0 rendered FPS. A foreground window covered the source chart in this run, so the LAN result does not supply a visible-frame time.
