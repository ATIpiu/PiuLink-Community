package com.limelight.piulink.virtualkeys;

/**
 * Converts vertical finger drag distance into mouse wheel clicks.
 * Dragging up (negative dy) scrolls up with positive clicks; dragging down scrolls down.
 */
public final class VirtualScrollGesture {
    public static final float DEFAULT_STEP_DP = 14f;
    private static final int MAX_CLICKS_PER_EVENT = 120;

    private float accumulator;

    public byte consume(float dy, float thresholdPx) {
        if (thresholdPx <= 0f || Float.isNaN(dy) || dy == 0f) {
            return 0;
        }
        accumulator += dy;
        int clicks = 0;
        while (accumulator <= -thresholdPx && clicks < MAX_CLICKS_PER_EVENT) {
            clicks++;
            accumulator += thresholdPx;
        }
        while (accumulator >= thresholdPx && clicks > -MAX_CLICKS_PER_EVENT) {
            clicks--;
            accumulator -= thresholdPx;
        }
        if (clicks > MAX_CLICKS_PER_EVENT) {
            clicks = MAX_CLICKS_PER_EVENT;
            accumulator = 0f;
        } else if (clicks < -MAX_CLICKS_PER_EVENT) {
            clicks = -MAX_CLICKS_PER_EVENT;
            accumulator = 0f;
        }
        return (byte) clicks;
    }

    public void reset() {
        accumulator = 0f;
    }
}
