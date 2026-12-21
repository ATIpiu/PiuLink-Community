package com.limelight.binding.input.touch;

import com.limelight.piulink.PiuLinkRustBridge;

/**
 * Delegates trackpad tap classification to pure Rust (`android_app/input.rs`).
 */
public final class TouchpadTapClassifier {
    public enum Button {
        NONE,
        LEFT,
        RIGHT
    }

    private TouchpadTapClassifier() {
    }

    public static Button classify(int actionIndex,
                                  int maximumPointerCount,
                                  int pointerCountBeforeUp,
                                  boolean gestureWasCancelled,
                                  boolean gestureMoved,
                                  boolean gestureDragged,
                                  boolean gestureScrolled,
                                  boolean withinTapBounds,
                                  long elapsedMs,
                                  long tapTimeoutMs) {
        int code = PiuLinkRustBridge.nativeClassifyTouchpadTap(
                actionIndex, maximumPointerCount, pointerCountBeforeUp,
                gestureWasCancelled, gestureMoved, gestureDragged, gestureScrolled,
                withinTapBounds, elapsedMs, tapTimeoutMs);
        if (code == 1) return Button.LEFT;
        if (code == 2) return Button.RIGHT;
        return Button.NONE;
    }
}
