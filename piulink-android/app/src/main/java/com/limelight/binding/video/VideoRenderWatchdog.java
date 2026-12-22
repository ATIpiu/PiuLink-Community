package com.limelight.binding.video;

/**
 * Tracks frame-submission and surface-confirmed render timestamps separately for the
 * video stall watchdog.
 *
 * On API 23+, once {@link #noteFrameRendered(long)} has been observed from
 * {@code MediaCodec.OnFrameRenderedListener}, buffer submission alone no longer updates
 * the authoritative render clock or clears stall recovery attempts. Devices whose codecs
 * never invoke {@code OnFrameRenderedListener} (or API &lt; 23) degrade gracefully to the
 * submission clock so normal playback is not falsely reported as stalled.
 */
final class VideoRenderWatchdog {
    private final boolean renderCallbackSupported;
    private volatile long lastSubmittedFrameAtMs;
    private volatile long lastConfirmedRenderAtMs;
    private volatile long resetAtMs;
    private volatile boolean renderCallbackObserved;
    private volatile boolean sessionRenderCallbackEverObserved;

    VideoRenderWatchdog(boolean renderCallbackSupported) {
        this.renderCallbackSupported = renderCallbackSupported;
    }

    void reset() {
        lastSubmittedFrameAtMs = 0L;
        lastConfirmedRenderAtMs = 0L;
        resetAtMs = 0L;
        renderCallbackObserved = false;
        // Preserve sessionRenderCallbackEverObserved across decoder resets so a codec/Surface
        // that previously delivered OnFrameRenderedListener callbacks cannot permanently hide
        // a black screen by continuing to submit output buffers after reset without rendering.
    }

    /**
     * Records a decoded output buffer released to the Surface.
     *
     * @return {@code true} if submission counts as authoritative render progress
     *         (API &lt; 23, or callback-less fallback before any render callback is observed).
     */
    boolean noteFrameSubmitted(long nowMs) {
        lastSubmittedFrameAtMs = nowMs;
        if (resetAtMs == 0L && sessionRenderCallbackEverObserved && !renderCallbackObserved) {
            resetAtMs = nowMs;
        }
        return !renderCallbackSupported || !sessionRenderCallbackEverObserved;
    }

    /**
     * Records a surface-confirmed frame delivery from {@code OnFrameRenderedListener}.
     */
    void noteFrameRendered(long nowMs) {
        lastConfirmedRenderAtMs = nowMs;
        renderCallbackObserved = true;
        sessionRenderCallbackEverObserved = true;
    }

    boolean isRenderCallbackObserved() {
        return renderCallbackObserved;
    }

    long getLastSubmittedFrameAgeMs(long nowMs) {
        long last = lastSubmittedFrameAtMs;
        return last == 0L ? -1L : Math.max(0L, nowMs - last);
    }

    long getLastConfirmedRenderAgeMs(long nowMs) {
        long last = lastConfirmedRenderAtMs;
        return last == 0L ? -1L : Math.max(0L, nowMs - last);
    }

    long getEffectiveRenderAgeMs(long nowMs) {
        if (renderCallbackSupported && renderCallbackObserved) {
            return getLastConfirmedRenderAgeMs(nowMs);
        }
        if (renderCallbackSupported && sessionRenderCallbackEverObserved) {
            long start = resetAtMs;
            return start == 0L ? getLastSubmittedFrameAgeMs(nowMs) : Math.max(0L, nowMs - start);
        }
        return getLastSubmittedFrameAgeMs(nowMs);
    }
}
