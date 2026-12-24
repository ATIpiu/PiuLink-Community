package com.limelight.piulink.virtualkeys;

/**
 * Accumulates pointer positions into relative mouse movement deltas while a drag key is held.
 * Fractional movement is carried over so slow drags do not get rounded away.
 */
final class VirtualMouseDragGesture {
    private boolean tracking;
    private float lastX;
    private float lastY;
    private float remainderX;
    private float remainderY;
    private int deltaX;
    private int deltaY;

    void start(float x, float y) {
        tracking = true;
        lastX = x;
        lastY = y;
        remainderX = 0f;
        remainderY = 0f;
        deltaX = 0;
        deltaY = 0;
    }

    void reset() {
        tracking = false;
        remainderX = 0f;
        remainderY = 0f;
        deltaX = 0;
        deltaY = 0;
    }

    boolean update(float x, float y) {
        if (!tracking) {
            return false;
        }
        remainderX += x - lastX;
        remainderY += y - lastY;
        lastX = x;
        lastY = y;
        deltaX = Math.round(remainderX);
        deltaY = Math.round(remainderY);
        remainderX -= deltaX;
        remainderY -= deltaY;
        return deltaX != 0 || deltaY != 0;
    }

    int getDeltaX() {
        return deltaX;
    }

    int getDeltaY() {
        return deltaY;
    }
}
