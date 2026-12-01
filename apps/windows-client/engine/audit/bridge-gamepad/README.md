# Windows virtual-gamepad bridge

Receiver 6.1.0-piulink.60 validates the existing named-pipe gamepad
message in Rust. It passes the seven validated fields to the Qt
session for deadzone processing, controller arrival and delivery.
The Rust parser retains the earlier Windows rules for field order,
first occurrences, numeric prefixes and range rejection.

RustAnything 5.0.2 matched 39 original Windows C++ commands
against the linked Rust ABI. The 110 portable tests passed. The
normal receiver build confirmed the Rust export in the PE image.

The original paired Windows receiver streamed HEVC at 60.2 FPS
from an isolated Rust Host. The real named pipe sent an A-button
report, both triggers and all four axes. Windows XInput read all
seven values. Reports with missing or out-of-range fields were
ignored, a neutral report reached the controller, and the device
was removed on disconnect. The same fixture passed against
the previous receiver.
