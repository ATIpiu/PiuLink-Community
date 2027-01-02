package com.limelight.piulink;

import com.limelight.nvstream.jni.MoonBridge;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;

/** Maps the Rust viewport transform to Android's original, untransformed video origin. */
public final class StreamViewport {
    public static final float MAX_ZOOM = 16f;

    private static final int INITIALIZE = 0;
    private static final int LAYOUT = 1;
    private static final int PINCH = 2;
    private static final int POSITION = 3;
    private static final int MOVE_POINTER = 4;
    private static final int CAPTURE_CHANGED = 5;
    private static final int PAN = 6;
    private static final int SET_KEEP_KEYBOARD_ZOOM = 7;
    private static final int PINCH_AND_PAN = 8;

    private static final int NATIVE_SIZE = probeNativeSize();

    private static int probeNativeSize() {
        try {
            int size = MoonBridge.rustViewportSize();
            return size > 0 ? size : 0;
        } catch (UnsatisfiedLinkError | NoClassDefFoundError | ExceptionInInitializerError ignored) {
            return 0;
        }
    }

    private final ByteBuffer state = NATIVE_SIZE > 0
            ? ByteBuffer.allocateDirect(NATIVE_SIZE).order(ByteOrder.nativeOrder())
            : null;
    private float width, height, left, top, right, bottom;
    private float zoom = 1f, manualX, manualY;
    private float caretX = Float.NaN, caretY = Float.NaN, pointerX = Float.NaN, pointerY = Float.NaN;
    private boolean keyboard, centerCaret = true, keepKeyboardZoom, zoomLocked;
    private boolean keyboardManualZoom;
    public float scale = 1f, x, y;

    public StreamViewport() {
        if (state != null && !step(INITIALIZE, 0, 0, 0, 0, 0, 0, false))
            throw new IllegalStateException("Unable to initialize the native stream viewport");
    }

    public boolean isZoomed() { return zoom > 1f; }

    public void setZoomLocked(boolean locked) { zoomLocked = locked; }

    public void setKeepKeyboardZoom(boolean keep) {
        if (keepKeyboardZoom == keep) return;
        if (keep && keyboard && !keyboardManualZoom) {
            zoom = Math.max(1f, scale);
            manualX = x;
            manualY = y;
        }
        keepKeyboardZoom = keep;
        if (state != null) {
            step(SET_KEEP_KEYBOARD_ZOOM, 0, 0, 0, 0, 0, 0, keep);
        } else {
            updateFallback();
        }
    }

    public void captureChanged() {
        if (state != null) {
            step(CAPTURE_CHANGED, 0, 0, 0, 0, 0, 0, false);
            return;
        }
        pointerX = caretX = Float.NaN;
        centerCaret = true;
        manualX = (left + right - width * zoom) / 2;
        manualY = (top + bottom - height * zoom) / 2;
        updateFallback();
    }

    public boolean movePointer(float dx, float dy) {
        if (state != null) {
            return step(MOVE_POINTER, dx, dy, 0, 0, 0, 0, false);
        }
        if (keyboard || !isZoomed() || Float.isNaN(pointerX) || (dx == 0 && dy == 0)) return false;
        position(Math.max(0f, Math.min(1f, pointerX + dx)),
                Math.max(0f, Math.min(1f, pointerY + dy)), false);
        return true;
    }

    public static float approach(float shown, float target, float elapsedMs, float responseMs) {
        if (!Float.isFinite(target)) {
            return Float.isFinite(shown) ? shown : 0f;
        }
        if (!Float.isFinite(shown) || !Float.isFinite(elapsedMs)
                || !Float.isFinite(responseMs) || responseMs <= 0f) {
            return target;
        }
        if (elapsedMs <= 0f) {
            return shown;
        }
        if (NATIVE_SIZE > 0) {
            return MoonBridge.rustViewportApproach(shown, target, elapsedMs, responseMs);
        }
        float remaining = target - shown;
        if (Math.abs(remaining) <= 0.4f) return target;
        return target - remaining * (float) Math.exp(-elapsedMs / responseMs);
    }

    public void layout(float w, float h, float l, float t, float r, float b, boolean ime) {
        if (state != null) {
            step(LAYOUT, w, h, l, t, r, b, ime);
            return;
        }
        if (w <= 0 || h <= 0 || r <= l || b <= t) return;
        if (keyboard != ime) {
            caretX = Float.NaN;
            if (!ime) pointerX = Float.NaN;
            centerCaret = true;
            keyboardManualZoom = false;
        }
        if (width != w || height != h || bottom != b) centerCaret = true;
        width = w; height = h; left = l; top = t; right = r; bottom = b; keyboard = ime;
        updateFallback();
    }

    public void pinch(float factor, float anchorX, float anchorY) {
        if (zoomLocked) return;
        if (state != null) {
            step(PINCH, factor, anchorX, anchorY, 0, 0, 0, false);
            return;
        }
        if (width <= 0 || scale <= 0 || factor <= 0 || !Float.isFinite(factor)
                || !Float.isFinite(anchorX) || !Float.isFinite(anchorY)) return;
        // While the keyboard is open without keep-zoom, the displayed scale can
        // differ from the saved zoom. Start a manual gesture from what is shown.
        boolean autoKeyboard = keyboard && !keepKeyboardZoom && !keyboardManualZoom;
        float next = Math.max(1f, Math.min(MAX_ZOOM, scale * factor));
        manualX = anchorX - (anchorX - x) * next / scale;
        manualY = anchorY - (anchorY - y) * next / scale;
        zoom = next;
        if (autoKeyboard) keyboardManualZoom = true;
        if (zoom == 1f) {
            if (keyboard && !keepKeyboardZoom) {
                // Match the keyboard's minimum auto-sized view while it is open.
                manualX = (left + right - width) / 2f;
                manualY = (top + bottom - height) / 2f;
            } else {
                manualX = manualY = 0;
            }
        }
        pointerX = Float.NaN;
        updateFallback();
    }

    public void pan(float dx, float dy) {
        if (state != null) {
            step(PAN, dx, dy, 0, 0, 0, 0, false);
            return;
        }
        if (width <= 0 || !Float.isFinite(dx) || !Float.isFinite(dy)) return;
        if (keyboard && !keepKeyboardZoom && !keyboardManualZoom) {
            // A plain pan on the auto-sized keyboard view must begin from the
            // displayed transform instead of silently editing saved state.
            if (scale <= 1f) return;
            zoom = scale;
            manualX = x;
            manualY = y;
            keyboardManualZoom = true;
        }
        if (zoom <= 1f) return;
        float baseX = (keyboard && keepKeyboardZoom) ? x : manualX;
        float baseY = (keyboard && keepKeyboardZoom) ? y : manualY;
        manualX = boundFree(baseX + dx, width * zoom, left, right);
        manualY = boundFree(baseY + dy, height * zoom, top, bottom);
        pointerX = Float.NaN;
        updateFallback();
    }

    public void pinchAndPan(float factor, float anchorX, float anchorY, float dx, float dy) {
        if (zoomLocked) return;
        if (state != null) {
            step(PINCH_AND_PAN, factor, anchorX, anchorY, dx, dy, 0, false);
            return;
        }
        if (width <= 0 || !Float.isFinite(dx) || !Float.isFinite(dy)) return;
        if (scale > 0 && factor > 0 && Float.isFinite(factor)
                && Float.isFinite(anchorX) && Float.isFinite(anchorY)) {
            boolean autoKeyboard = keyboard && !keepKeyboardZoom && !keyboardManualZoom;
            float next = Math.max(1f, Math.min(MAX_ZOOM, scale * factor));
            manualX = anchorX - (anchorX - x) * next / scale;
            manualY = anchorY - (anchorY - y) * next / scale;
            zoom = next;
            if (autoKeyboard) keyboardManualZoom = true;
            if (zoom == 1f) {
                if (keyboard && !keepKeyboardZoom) {
                    manualX = (left + right - width) / 2f;
                    manualY = (top + bottom - height) / 2f;
                } else {
                    manualX = manualY = 0;
                }
                pointerX = Float.NaN;
            }
        }
        if (zoom > 1f) {
            manualX = boundFree(manualX + dx, width * zoom, left, right);
            manualY = boundFree(manualY + dy, height * zoom, top, bottom);
        }
        pointerX = Float.NaN;
        updateFallback();
    }

    public void position(float nx, float ny, boolean caret) {
        if (state != null) {
            step(POSITION, nx, ny, 0, 0, 0, 0, caret);
            return;
        }
        if (caret != keyboard || width <= 0) return;
        if (!(nx >= 0 && nx <= 1 && ny >= 0 && ny <= 1)) {
            if (caret) { caretX = Float.NaN; centerCaret = true; updateFallback(); }
            else pointerX = Float.NaN;
            return;
        }
        if (caret) {
            if (Float.isNaN(caretX)) centerCaret = true;
            caretX = nx; caretY = ny;
        } else {
            if (isZoomed() && !Float.isNaN(pointerX) && (pointerX != nx || pointerY != ny)) {
                manualX = follow(x, nx * width * zoom, left, right, false);
                manualY = follow(y, ny * height * zoom, top, bottom, false);
            }
            pointerX = nx; pointerY = ny;
        }
        updateFallback();
    }

    private boolean step(int operation, float a, float b, float c, float d, float e, float f, boolean flag) {
        if (!MoonBridge.rustViewportUpdate(state, operation, a, b, c, d, e, f, flag)) return false;
        scale = state.getFloat(0);
        x = state.getFloat(Float.BYTES);
        y = state.getFloat(2 * Float.BYTES);
        zoom = state.getFloat(3 * Float.BYTES);
        return true;
    }

    private void updateFallback() {
        if (width <= 0) return;
        if (keyboard && (keepKeyboardZoom || keyboardManualZoom)) {
            // Keep the user's current zoom and pan while the keyboard is open,
            // then continue from the displayed state after a manual gesture.
            scale = zoom;
            if (zoom > 1f) {
                x = boundFree(manualX, width * scale, left, right);
                y = boundFree(manualY, height * scale, top, bottom);
            } else {
                x = bound(manualX, width * scale, left, right);
                y = bound(manualY, height * scale, top, bottom);
            }
        } else if (keyboard && !Float.isFinite(caretX)) {
            // With keep-zoom off, opening the keyboard resets the presentation to
            // a stable full-width view instead of silently preserving the previous
            // zoom. Center on the last pointer (or screen center).
            float widthFit = (right - left) / width;
            scale = widthFit;
            float focusX = Float.isFinite(pointerX) ? pointerX : 0.5f;
            float focusY = Float.isFinite(pointerY) ? pointerY : 0.5f;
            x = bound(follow(x, focusX * width * scale, left, right, true), width * scale, left, right);
            y = bound(follow(y, focusY * height * scale, top, bottom, true), height * scale, top, bottom);
        } else if (keyboard) {
            // With keep-zoom off, a host caret gets a fixed comfortable zoom.
            // Using max(1.35, zoom) made the internal zoom and displayed scale
            // diverge below 1.35, causing a jump on keyboard close.
            scale = 1.35f;
            x = bound(follow(x, caretX * width * scale, left, right, centerCaret), width * scale, left, right);
            y = bound(follow(y, caretY * height * scale, top, bottom, centerCaret), height * scale, top, bottom);
            centerCaret = false;
        } else {
            scale = zoom;
            if (zoom > 1f) {
                x = manualX = boundFree(manualX, width * scale, left, right);
                y = manualY = boundFree(manualY, height * scale, top, bottom);
            } else {
                x = manualX = bound(manualX, width * scale, left, right);
                y = manualY = bound(manualY, height * scale, top, bottom);
            }
        }
    }

    private static float follow(float offset, float point, float start, float end, boolean center) {
        if (center) return (start + end) / 2 - point;
        float margin = (end - start) * 0.14f;
        return Math.max(start + margin - point, Math.min(end - margin - point, offset));
    }

    private static float bound(float offset, float size, float start, float end) {
        if (size <= end - start) return (start + end - size) / 2;
        return Math.max(end - size, Math.min(start, offset));
    }

    private static float boundFree(float offset, float size, float start, float end) {
        float viewLen = end - start;
        float minVisible = Math.min(viewLen * 0.25f, size * 0.5f);
        float minOffset = start + minVisible - size;
        float maxOffset = end - minVisible;
        if (minOffset > maxOffset) return (start + end - size) / 2f;
        return Math.max(minOffset, Math.min(maxOffset, offset));
    }
}
