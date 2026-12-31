package com.limelight.piulink.virtualkeys;

/**
 * Accumulates finger movement inside a 3D camera look pad into smooth relative mouse deltas.
 * Preserves fractional sub-pixel remainders across events and applies sensitivity and axis inversion
 * so slow micro-aiming and fast 180-degree camera flicks both feel crisp like native mobile 3D games.
 */
final class VirtualCameraLookGesture {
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

    boolean isTracking() {
        return tracking;
    }

    boolean update(float x, float y, float sensitivity, boolean invertX, boolean invertY) {
        if (!tracking) {
            return false;
        }
        float safeSens = VirtualKeyItem.clamp(
                sensitivity,
                VirtualKeyItem.MIN_CAMERA_SENSITIVITY,
                VirtualKeyItem.MAX_CAMERA_SENSITIVITY);
        float dx = (x - lastX) * safeSens;
        float dy = (y - lastY) * safeSens;
        if (invertX) {
            dx = -dx;
        }
        if (invertY) {
            dy = -dy;
        }
        lastX = x;
        lastY = y;

        remainderX += dx;
        remainderY += dy;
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
