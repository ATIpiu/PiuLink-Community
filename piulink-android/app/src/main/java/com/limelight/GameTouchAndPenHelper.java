package com.limelight;

import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.View;

import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.ui.StreamView;

/**
 * Pure coordinate/contact-area conversion and pen/multi-touch event dispatch
 * extracted from {@link Game}.
 */
final class GameTouchAndPenHelper {
    private GameTouchAndPenHelper() { }

    static byte getLiTouchTypeFromEvent(MotionEvent event) {
        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_DOWN:
            case MotionEvent.ACTION_POINTER_DOWN:
                return MoonBridge.LI_TOUCH_EVENT_DOWN;

            case MotionEvent.ACTION_UP:
            case MotionEvent.ACTION_POINTER_UP:
                if ((event.getFlags() & MotionEvent.FLAG_CANCELED) != 0) {
                    return MoonBridge.LI_TOUCH_EVENT_CANCEL;
                } else {
                    return MoonBridge.LI_TOUCH_EVENT_UP;
                }

            case MotionEvent.ACTION_MOVE:
                return MoonBridge.LI_TOUCH_EVENT_MOVE;

            case MotionEvent.ACTION_CANCEL:
                return MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL;

            case MotionEvent.ACTION_HOVER_ENTER:
            case MotionEvent.ACTION_HOVER_MOVE:
                return MoonBridge.LI_TOUCH_EVENT_HOVER;

            case MotionEvent.ACTION_HOVER_EXIT:
                return MoonBridge.LI_TOUCH_EVENT_HOVER_LEAVE;

            case MotionEvent.ACTION_BUTTON_PRESS:
            case MotionEvent.ACTION_BUTTON_RELEASE:
                return MoonBridge.LI_TOUCH_EVENT_BUTTON_ONLY;

            default:
                return -1;
        }
    }

    static float[] getStreamViewRelativeNormalizedXY(StreamView streamView, View view, MotionEvent event, int pointerIndex) {
        if (streamView == null || event == null || pointerIndex < 0 || pointerIndex >= event.getPointerCount()) {
            return new float[] { 0.0f, 0.0f };
        }

        int width = streamView.getWidth();
        int height = streamView.getHeight();
        if (width <= 0 || height <= 0) {
            return new float[] { 0.0f, 0.0f };
        }

        float normalizedX = event.getX(pointerIndex);
        float normalizedY = event.getY(pointerIndex);

        if (view != null && view != streamView) {
            float scaleX = streamView.getScaleX();
            float scaleY = streamView.getScaleY();
            if (scaleX <= 0.0f || scaleY <= 0.0f) {
                return new float[] { 0.0f, 0.0f };
            }
            normalizedX = (normalizedX + view.getX() - streamView.getX()) / scaleX;
            normalizedY = (normalizedY + view.getY() - streamView.getY()) / scaleY;
        }

        normalizedX = Math.max(normalizedX, 0.0f);
        normalizedY = Math.max(normalizedY, 0.0f);

        normalizedX = Math.min(normalizedX, width);
        normalizedY = Math.min(normalizedY, height);

        normalizedX /= width;
        normalizedY /= height;

        return new float[] { normalizedX, normalizedY };
    }

    private static float normalizeValueInRange(float value, InputDevice.MotionRange range) {
        float span = range.getRange();
        if (span <= 0.0f) {
            return 0.0f;
        }
        return (value - range.getMin()) / span;
    }

    private static float getPressureOrDistance(MotionEvent event, int pointerIndex) {
        InputDevice dev = event.getDevice();
        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_HOVER_ENTER:
            case MotionEvent.ACTION_HOVER_MOVE:
            case MotionEvent.ACTION_HOVER_EXIT:
                if (dev != null) {
                    InputDevice.MotionRange distanceRange = dev.getMotionRange(MotionEvent.AXIS_DISTANCE, event.getSource());
                    if (distanceRange != null) {
                        return normalizeValueInRange(event.getAxisValue(MotionEvent.AXIS_DISTANCE, pointerIndex), distanceRange);
                    }
                }
                return 0.0f;

            default:
                float pressure = event.getPressure(pointerIndex);
                if (Float.isNaN(pressure) || Float.isInfinite(pressure)) {
                    return 0.0f;
                }
                return Math.max(0.0f, Math.min(1.0f, pressure));
        }
    }

    private static short getRotationDegrees(MotionEvent event, int pointerIndex) {
        InputDevice dev = event.getDevice();
        if (dev != null) {
            if (dev.getMotionRange(MotionEvent.AXIS_ORIENTATION, event.getSource()) != null) {
                short rotationDegrees = (short) Math.toDegrees(event.getOrientation(pointerIndex));
                if (rotationDegrees < 0) {
                    rotationDegrees += 360;
                }
                return rotationDegrees;
            }
        }
        return MoonBridge.LI_ROT_UNKNOWN;
    }

    private static float[] polarToCartesian(float r, float theta) {
        return new float[] { (float) (r * Math.cos(theta)), (float) (r * Math.sin(theta)) };
    }

    private static float cartesianToR(float[] point) {
        return (float) Math.sqrt(Math.pow(point[0], 2) + Math.pow(point[1], 2));
    }

    private static float[] getStreamViewNormalizedContactArea(StreamView streamView, MotionEvent event, int pointerIndex) {
        if (streamView == null || event == null || pointerIndex < 0 || pointerIndex >= event.getPointerCount()) {
            return new float[] { 0.0f, 0.0f };
        }

        float orientation;

        if (event.getDevice() == null || event.getDevice().getMotionRange(MotionEvent.AXIS_ORIENTATION, event.getSource()) == null) {
            orientation = (float) (Math.PI / 4);
        } else {
            orientation = event.getOrientation(pointerIndex);
        }

        float contactAreaMajor, contactAreaMinor;
        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_HOVER_ENTER:
            case MotionEvent.ACTION_HOVER_MOVE:
            case MotionEvent.ACTION_HOVER_EXIT:
                contactAreaMajor = event.getToolMajor(pointerIndex);
                contactAreaMinor = event.getToolMinor(pointerIndex);
                break;

            default:
                contactAreaMajor = event.getTouchMajor(pointerIndex);
                contactAreaMinor = event.getTouchMinor(pointerIndex);
                break;
        }

        float scale = Math.max(1f, streamView.getScaleX());
        contactAreaMajor /= scale;
        contactAreaMinor /= scale;
        float[] contactAreaMajorCartesian = polarToCartesian(contactAreaMajor, orientation);
        float[] contactAreaMinorCartesian = polarToCartesian(contactAreaMinor, (float) (orientation + (Math.PI / 2)));

        int width = streamView.getWidth();
        int height = streamView.getHeight();
        if (width <= 0 || height <= 0) {
            return new float[] { 0.0f, 0.0f };
        }

        contactAreaMajorCartesian[0] = Math.min(Math.abs(contactAreaMajorCartesian[0]), width) / width;
        contactAreaMinorCartesian[0] = Math.min(Math.abs(contactAreaMinorCartesian[0]), width) / width;
        contactAreaMajorCartesian[1] = Math.min(Math.abs(contactAreaMajorCartesian[1]), height) / height;
        contactAreaMinorCartesian[1] = Math.min(Math.abs(contactAreaMinorCartesian[1]), height) / height;

        return new float[] { cartesianToR(contactAreaMajorCartesian), cartesianToR(contactAreaMinorCartesian) };
    }

    private static boolean sendPenEventForPointer(StreamView streamView, NvConnection conn, View view,
                                                  MotionEvent event, byte eventType, byte toolType, int pointerIndex) {
        byte penButtons = 0;
        if ((event.getButtonState() & MotionEvent.BUTTON_STYLUS_PRIMARY) != 0) {
            penButtons |= MoonBridge.LI_PEN_BUTTON_PRIMARY;
        }
        if ((event.getButtonState() & MotionEvent.BUTTON_STYLUS_SECONDARY) != 0) {
            penButtons |= MoonBridge.LI_PEN_BUTTON_SECONDARY;
        }

        byte tiltDegrees = MoonBridge.LI_TILT_UNKNOWN;
        InputDevice dev = event.getDevice();
        if (dev != null) {
            if (dev.getMotionRange(MotionEvent.AXIS_TILT, event.getSource()) != null) {
                double tilt = Math.toDegrees(event.getAxisValue(MotionEvent.AXIS_TILT, pointerIndex));
                if (Double.isFinite(tilt)) {
                    tiltDegrees = (byte) Math.max(0.0, Math.min(90.0, tilt));
                }
            }
        }

        float[] normalizedCoords = getStreamViewRelativeNormalizedXY(streamView, view, event, pointerIndex);
        float[] normalizedContactArea = getStreamViewNormalizedContactArea(streamView, event, pointerIndex);
        return conn.sendPenEvent(eventType, toolType, penButtons,
                normalizedCoords[0], normalizedCoords[1],
                getPressureOrDistance(event, pointerIndex),
                normalizedContactArea[0], normalizedContactArea[1],
                getRotationDegrees(event, pointerIndex), tiltDegrees) != MoonBridge.LI_ERR_UNSUPPORTED;
    }

    private static byte convertToolTypeToStylusToolType(MotionEvent event, int pointerIndex) {
        switch (event.getToolType(pointerIndex)) {
            case MotionEvent.TOOL_TYPE_ERASER:
                return MoonBridge.LI_TOOL_TYPE_ERASER;
            case MotionEvent.TOOL_TYPE_STYLUS:
                return MoonBridge.LI_TOOL_TYPE_PEN;
            default:
                return MoonBridge.LI_TOOL_TYPE_UNKNOWN;
        }
    }

    static boolean trySendPenEvent(StreamView streamView, NvConnection conn, View view, MotionEvent event) {
        if (conn == null || event == null) {
            return false;
        }
        byte eventType = getLiTouchTypeFromEvent(event);
        if (eventType < 0) {
            return false;
        }

        if (event.getActionMasked() == MotionEvent.ACTION_MOVE) {
            boolean handledStylusEvent = false;
            for (int i = 0; i < event.getPointerCount(); i++) {
                byte toolType = convertToolTypeToStylusToolType(event, i);
                if (toolType == MoonBridge.LI_TOOL_TYPE_UNKNOWN) {
                    continue;
                } else {
                    handledStylusEvent = true;
                }

                if (!sendPenEventForPointer(streamView, conn, view, event, eventType, toolType, i)) {
                    return false;
                }
            }
            return handledStylusEvent;
        } else if (event.getActionMasked() == MotionEvent.ACTION_CANCEL) {
            return conn.sendPenEvent(MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL, MoonBridge.LI_TOOL_TYPE_UNKNOWN, (byte) 0,
                    0, 0, 0, 0, 0,
                    MoonBridge.LI_ROT_UNKNOWN, MoonBridge.LI_TILT_UNKNOWN) != MoonBridge.LI_ERR_UNSUPPORTED;
        } else {
            byte toolType = convertToolTypeToStylusToolType(event, event.getActionIndex());
            if (toolType == MoonBridge.LI_TOOL_TYPE_UNKNOWN) {
                return false;
            }
            return sendPenEventForPointer(streamView, conn, view, event, eventType, toolType, event.getActionIndex());
        }
    }

    private static boolean sendTouchEventForPointer(StreamView streamView, NvConnection conn, View view,
                                                    MotionEvent event, byte eventType, int pointerIndex) {
        float[] normalizedCoords = getStreamViewRelativeNormalizedXY(streamView, view, event, pointerIndex);
        float[] normalizedContactArea = getStreamViewNormalizedContactArea(streamView, event, pointerIndex);
        return conn.sendTouchEvent(eventType, event.getPointerId(pointerIndex),
                normalizedCoords[0], normalizedCoords[1],
                getPressureOrDistance(event, pointerIndex),
                normalizedContactArea[0], normalizedContactArea[1],
                getRotationDegrees(event, pointerIndex)) != MoonBridge.LI_ERR_UNSUPPORTED;
    }

    static boolean trySendTouchEvent(StreamView streamView, NvConnection conn, View view, MotionEvent event) {
        if (conn == null || event == null) {
            return false;
        }
        byte eventType = getLiTouchTypeFromEvent(event);
        if (eventType < 0) {
            return false;
        }

        if (event.getActionMasked() == MotionEvent.ACTION_MOVE) {
            for (int i = 0; i < event.getPointerCount(); i++) {
                if (!sendTouchEventForPointer(streamView, conn, view, event, eventType, i)) {
                    return false;
                }
            }
            return true;
        } else if (event.getActionMasked() == MotionEvent.ACTION_CANCEL) {
            return conn.sendTouchEvent(MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL, 0,
                    0, 0, 0, 0, 0,
                    MoonBridge.LI_ROT_UNKNOWN) != MoonBridge.LI_ERR_UNSUPPORTED;
        } else {
            return sendTouchEventForPointer(streamView, conn, view, event, eventType, event.getActionIndex());
        }
    }
}
