package com.limelight.binding.input;

import com.limelight.piulink.PiuLinkRustBridge;

/** Delegates subpixel relative mouse motion accumulation to pure Rust (`android_app/input.rs`). */
public final class RelativeMouseMotion {
    private short x;
    private short y;

    public void update(int sourceDeviceId, float dx, float dy) {
        int packed = PiuLinkRustBridge.nativeRelativeMouseUpdate(sourceDeviceId, dx, dy);
        x = (short) (packed >>> 16);
        y = (short) (packed & 0xffff);
    }

    public short getX() { return x; }
    public short getY() { return y; }

    public void reset() {
        PiuLinkRustBridge.nativeRelativeMouseReset();
        x = y = 0;
    }
}
