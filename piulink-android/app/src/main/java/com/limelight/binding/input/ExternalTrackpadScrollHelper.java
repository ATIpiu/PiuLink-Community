package com.limelight.binding.input;

import android.os.Build;
import android.view.InputDevice;
import android.view.MotionEvent;

/**
 * Translates external touchpad/trackpad two-finger scroll events into high-resolution
 * mouse scroll deltas (120 units = 1 wheel detent) across all Android delivery paths:
 *
 * 1. Android 14+ (API 34+) uncaptured touchpad two-finger swipes
 *    ({@link MotionEvent#CLASSIFICATION_TWO_FINGER_SWIPE} delivered via {@code onTouch}
 *    with {@link MotionEvent#AXIS_GESTURE_SCROLL_X_DISTANCE}/{@link MotionEvent#AXIS_GESTURE_SCROLL_Y_DISTANCE}).
 * 2. Pointer-captured raw {@link InputDevice#SOURCE_TOUCHPAD} multi-finger touch streams
 *    delivered via {@code onCapturedPointer}, where Android disables system gesture recognition.
 * 3. Standard {@link MotionEvent#ACTION_SCROLL} events with fractional
 *    {@link MotionEvent#AXIS_VSCROLL}/{@link MotionEvent#AXIS_HSCROLL} deltas that would
 *    otherwise be truncated to zero when cast directly to {@code short}.
 */
public final class ExternalTrackpadScrollHelper {
    public static final float WHEEL_DELTA = 120.0f;
    static final float DEFAULT_SCROLL_FACTOR_PX = 128.0f;
    static final float TOUCHPAD_MM_PER_DETENT = 7.0f;
    static final float TOUCHPAD_SPAN_FRACTION_PER_DETENT = 0.10f;

    public interface ScrollSink {
        void onScroll(short verticalHighRes, short horizontalHighRes);
    }

    private float accumV;
    private float accumH;

    // Android 14+ CLASSIFICATION_TWO_FINGER_SWIPE state
    private boolean twoFingerSwipeActive;
    private boolean hasLastSwipePos;
    private float lastSwipeX;
    private float lastSwipeY;

    // Captured SOURCE_TOUCHPAD raw multi-finger state
    private boolean touchpadTwoFingerActive;
    private boolean suppressTouchpadCursorUntilAllUp;
    private boolean touchpadTrackIdsValid;
    private int touchpadTrackId0;
    private int touchpadTrackId1;
    private float lastTouchpadMidX;
    private float lastTouchpadMidY;

    public void reset() {
        accumV = 0f;
        accumH = 0f;
        twoFingerSwipeActive = false;
        hasLastSwipePos = false;
        lastSwipeX = 0f;
        lastSwipeY = 0f;
        touchpadTwoFingerActive = false;
        suppressTouchpadCursorUntilAllUp = false;
        touchpadTrackIdsValid = false;
        touchpadTrackId0 = -1;
        touchpadTrackId1 = -1;
        lastTouchpadMidX = 0f;
        lastTouchpadMidY = 0f;
    }

    private void resetAccumulators() {
        accumV = 0f;
        accumH = 0f;
    }

    public static boolean isTwoFingerSwipeEvent(MotionEvent event) {
        return event != null
                && Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE
                && event.getClassification() == MotionEvent.CLASSIFICATION_TWO_FINGER_SWIPE;
    }

    public static float computeTouchpadHighResPerUnit(
            float resolutionUnitsPerMm,
            float axisRange,
            float fallbackScrollFactorPx) {
        if (Float.isFinite(resolutionUnitsPerMm) && resolutionUnitsPerMm > 0f) {
            return WHEEL_DELTA / (resolutionUnitsPerMm * TOUCHPAD_MM_PER_DETENT);
        }
        if (Float.isFinite(axisRange) && axisRange > 0f) {
            return WHEEL_DELTA / (axisRange * TOUCHPAD_SPAN_FRACTION_PER_DETENT);
        }
        return WHEEL_DELTA / sanitizeFactor(fallbackScrollFactorPx, DEFAULT_SCROLL_FACTOR_PX);
    }

    private static float sanitizeFactor(float value, float fallback) {
        return Float.isFinite(value) && value > 0f ? value : fallback;
    }

    private static short clampToShort(int value) {
        if (value > Short.MAX_VALUE) return Short.MAX_VALUE;
        if (value < Short.MIN_VALUE) return Short.MIN_VALUE;
        return (short) value;
    }

    private void emitAccumulated(float deltaVHighRes, float deltaHHighRes, ScrollSink sink) {
        if (sink == null) return;
        if (Float.isFinite(deltaVHighRes)) {
            accumV += deltaVHighRes;
        }
        if (Float.isFinite(deltaHHighRes)) {
            accumH += deltaHHighRes;
        }
        int outV = (int) accumV;
        int outH = (int) accumH;
        accumV -= outV;
        accumH -= outH;
        if (outV != 0 || outH != 0) {
            sink.onScroll(clampToShort(outV), clampToShort(outH));
        }
    }

    /**
     * Handles {@link MotionEvent#ACTION_SCROLL} axis values (including historical samples)
     * with fractional high-res accumulation so slow trackpad scrolls are not truncated to 0.
     */
    public void handleActionScroll(MotionEvent event, ScrollSink sink) {
        if (event == null || sink == null) return;
        float vScroll = 0f;
        float hScroll = 0f;
        int historySize = event.getHistorySize();
        for (int i = 0; i < historySize; i++) {
            vScroll += event.getHistoricalAxisValue(MotionEvent.AXIS_VSCROLL, i);
            hScroll += event.getHistoricalAxisValue(MotionEvent.AXIS_HSCROLL, i);
        }
        vScroll += event.getAxisValue(MotionEvent.AXIS_VSCROLL);
        hScroll += event.getAxisValue(MotionEvent.AXIS_HSCROLL);
        onActionScroll(vScroll, hScroll, sink);
    }

    void onActionScroll(float vScroll, float hScroll, ScrollSink sink) {
        emitAccumulated(vScroll * WHEEL_DELTA, hScroll * WHEEL_DELTA, sink);
    }

    /**
     * Handles Android 14+ {@link MotionEvent#CLASSIFICATION_TWO_FINGER_SWIPE} events.
     */
    public void handleTwoFingerSwipe(
            MotionEvent event,
            float verticalScrollFactorPx,
            float horizontalScrollFactorPx,
            ScrollSink sink) {
        if (event == null || Build.VERSION.SDK_INT < Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            return;
        }
        int action = event.getActionMasked();
        float distX = 0f;
        float distY = 0f;
        if (action == MotionEvent.ACTION_MOVE) {
            int historySize = event.getHistorySize();
            for (int i = 0; i < historySize; i++) {
                distX += event.getHistoricalAxisValue(MotionEvent.AXIS_GESTURE_SCROLL_X_DISTANCE, i);
                distY += event.getHistoricalAxisValue(MotionEvent.AXIS_GESTURE_SCROLL_Y_DISTANCE, i);
            }
            distX += event.getAxisValue(MotionEvent.AXIS_GESTURE_SCROLL_X_DISTANCE);
            distY += event.getAxisValue(MotionEvent.AXIS_GESTURE_SCROLL_Y_DISTANCE);
        }
        float x = event.getPointerCount() > 0 ? event.getX(0) : 0f;
        float y = event.getPointerCount() > 0 ? event.getY(0) : 0f;
        onTwoFingerSwipe(action, x, y, distX, distY, verticalScrollFactorPx, horizontalScrollFactorPx, sink);
    }

    void onTwoFingerSwipe(
            int actionMasked,
            float x,
            float y,
            float scrollDistanceX,
            float scrollDistanceY,
            float verticalScrollFactorPx,
            float horizontalScrollFactorPx,
            ScrollSink sink) {
        switch (actionMasked) {
            case MotionEvent.ACTION_DOWN:
                twoFingerSwipeActive = true;
                hasLastSwipePos = true;
                lastSwipeX = x;
                lastSwipeY = y;
                resetAccumulators();
                return;
            case MotionEvent.ACTION_MOVE: {
                if (!twoFingerSwipeActive) {
                    twoFingerSwipeActive = true;
                    hasLastSwipePos = true;
                    lastSwipeX = x;
                    lastSwipeY = y;
                }
                float dx = scrollDistanceX;
                float dy = scrollDistanceY;
                if (dx == 0f && dy == 0f && hasLastSwipePos) {
                    // Fallback for OEM ROMs that move the fake finger without populating gesture axes.
                    dx = lastSwipeX - x;
                    dy = lastSwipeY - y;
                }
                lastSwipeX = x;
                lastSwipeY = y;
                hasLastSwipePos = true;

                float vScale = WHEEL_DELTA / sanitizeFactor(verticalScrollFactorPx, DEFAULT_SCROLL_FACTOR_PX);
                float hScale = WHEEL_DELTA / sanitizeFactor(horizontalScrollFactorPx, DEFAULT_SCROLL_FACTOR_PX);
                // Positive AXIS_GESTURE_SCROLL_Y_DISTANCE scrolls content down (negative WHEEL_DELTA).
                // Positive AXIS_GESTURE_SCROLL_X_DISTANCE scrolls content right (positive HWHEEL).
                emitAccumulated(-dy * vScale, dx * hScale, sink);
                return;
            }
            case MotionEvent.ACTION_UP:
            case MotionEvent.ACTION_CANCEL:
                twoFingerSwipeActive = false;
                hasLastSwipePos = false;
                resetAccumulators();
                return;
            default:
                return;
        }
    }

    /**
     * Handles raw {@link InputDevice#SOURCE_TOUCHPAD} touch events (e.g., during pointer capture).
     *
     * @return {@code true} if cursor movement should be suppressed for this event
     *         (multi-finger scrolling is active or remaining fingers are lifting after a scroll).
     */
    public boolean handleCapturedTouchpadMotion(
            MotionEvent event,
            float fallbackVerticalScrollFactorPx,
            float fallbackHorizontalScrollFactorPx,
            ScrollSink sink) {
        if (event == null) return false;
        int action = event.getActionMasked();
        int pointerCount = event.getPointerCount();

        InputDevice device = event.getDevice();
        int source = event.getSource();
        InputDevice.MotionRange xRange = device != null ? device.getMotionRange(MotionEvent.AXIS_X, source) : null;
        InputDevice.MotionRange yRange = device != null ? device.getMotionRange(MotionEvent.AXIS_Y, source) : null;
        float highResPerUnitX = computeTouchpadHighResPerUnit(
                xRange != null ? xRange.getResolution() : 0f,
                xRange != null ? xRange.getRange() : 0f,
                fallbackHorizontalScrollFactorPx);
        float highResPerUnitY = computeTouchpadHighResPerUnit(
                yRange != null ? yRange.getResolution() : 0f,
                yRange != null ? yRange.getRange() : 0f,
                fallbackVerticalScrollFactorPx);

        if (action == MotionEvent.ACTION_MOVE && pointerCount == 2) {
            int id0 = event.getPointerId(0);
            int id1 = event.getPointerId(1);
            int historySize = event.getHistorySize();
            for (int i = 0; i < historySize; i++) {
                onTouchpadPointerEvent(
                        action,
                        pointerCount,
                        id0, event.getHistoricalX(0, i), event.getHistoricalY(0, i),
                        id1, event.getHistoricalX(1, i), event.getHistoricalY(1, i),
                        highResPerUnitX, highResPerUnitY, sink);
            }
        }

        int id0 = pointerCount >= 1 ? event.getPointerId(0) : -1;
        float x0 = pointerCount >= 1 ? event.getX(0) : 0f;
        float y0 = pointerCount >= 1 ? event.getY(0) : 0f;
        int id1 = pointerCount >= 2 ? event.getPointerId(1) : -1;
        float x1 = pointerCount >= 2 ? event.getX(1) : 0f;
        float y1 = pointerCount >= 2 ? event.getY(1) : 0f;

        return onTouchpadPointerEvent(
                action, pointerCount,
                id0, x0, y0,
                id1, x1, y1,
                highResPerUnitX, highResPerUnitY, sink);
    }

    boolean onTouchpadPointerEvent(
            int actionMasked,
            int pointerCount,
            int pointerId0, float x0, float y0,
            int pointerId1, float x1, float y1,
            float highResPerUnitX,
            float highResPerUnitY,
            ScrollSink sink) {
        switch (actionMasked) {
            case MotionEvent.ACTION_DOWN:
                touchpadTwoFingerActive = false;
                suppressTouchpadCursorUntilAllUp = false;
                touchpadTrackIdsValid = false;
                resetAccumulators();
                return false;

            case MotionEvent.ACTION_POINTER_DOWN:
                suppressTouchpadCursorUntilAllUp = true;
                if (pointerCount == 2) {
                    touchpadTwoFingerActive = true;
                    touchpadTrackId0 = pointerId0;
                    touchpadTrackId1 = pointerId1;
                    touchpadTrackIdsValid = true;
                    lastTouchpadMidX = (x0 + x1) * 0.5f;
                    lastTouchpadMidY = (y0 + y1) * 0.5f;
                    resetAccumulators();
                } else {
                    touchpadTwoFingerActive = false;
                    touchpadTrackIdsValid = false;
                }
                return true;

            case MotionEvent.ACTION_MOVE:
                if (pointerCount == 2) {
                    float midX = (x0 + x1) * 0.5f;
                    float midY = (y0 + y1) * 0.5f;
                    if (!touchpadTwoFingerActive
                            || !touchpadTrackIdsValid
                            || touchpadTrackId0 != pointerId0
                            || touchpadTrackId1 != pointerId1) {
                        touchpadTwoFingerActive = true;
                        suppressTouchpadCursorUntilAllUp = true;
                        touchpadTrackId0 = pointerId0;
                        touchpadTrackId1 = pointerId1;
                        touchpadTrackIdsValid = true;
                        lastTouchpadMidX = midX;
                        lastTouchpadMidY = midY;
                    } else {
                        float dx = midX - lastTouchpadMidX;
                        float dy = midY - lastTouchpadMidY;
                        lastTouchpadMidX = midX;
                        lastTouchpadMidY = midY;
                        // Natural scroll direction (matches on-screen two-finger scroll):
                        // fingers moving down (+dy) -> scroll up (+WHEEL_DELTA),
                        // fingers moving right (+dx) -> scroll left (-HWHEEL).
                        emitAccumulated(dy * highResPerUnitY, -dx * highResPerUnitX, sink);
                    }
                    return true;
                }
                if (pointerCount > 2) {
                    touchpadTwoFingerActive = false;
                    suppressTouchpadCursorUntilAllUp = true;
                    touchpadTrackIdsValid = false;
                    return true;
                }
                return suppressTouchpadCursorUntilAllUp;

            case MotionEvent.ACTION_POINTER_UP:
                if (pointerCount <= 2) {
                    touchpadTwoFingerActive = false;
                    touchpadTrackIdsValid = false;
                    suppressTouchpadCursorUntilAllUp = true;
                }
                return true;

            case MotionEvent.ACTION_UP:
            case MotionEvent.ACTION_CANCEL: {
                boolean wasSuppressed = suppressTouchpadCursorUntilAllUp || touchpadTwoFingerActive;
                touchpadTwoFingerActive = false;
                suppressTouchpadCursorUntilAllUp = false;
                touchpadTrackIdsValid = false;
                resetAccumulators();
                return wasSuppressed;
            }

            default:
                return suppressTouchpadCursorUntilAllUp;
        }
    }
}
