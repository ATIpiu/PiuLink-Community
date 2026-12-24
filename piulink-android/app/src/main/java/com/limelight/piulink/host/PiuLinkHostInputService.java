package com.limelight.piulink.host;

import android.accessibilityservice.AccessibilityService;
import android.accessibilityservice.GestureDescription;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.graphics.Path;
import android.os.Build;
import android.os.Bundle;
import android.os.SystemClock;
import android.provider.Settings;
import android.text.TextUtils;
import android.util.DisplayMetrics;
import android.util.Log;
import android.util.SparseArray;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityNodeInfo;

import java.util.ArrayList;
import java.util.List;

/**
 * AccessibilityService providing full remote pointer, touch, scroll, navigation, and text input
 * injection when Android is acting as a PiuLink Host.
 */
public final class PiuLinkHostInputService extends AccessibilityService {
    private static final String TAG = "PiuLinkHostInputService";

    private static final int MOUSE_BUTTON_LEFT = 1;
    private static final int MOUSE_BUTTON_MIDDLE = 2;
    private static final int MOUSE_BUTTON_RIGHT = 3;

    private static final int MODIFIER_SHIFT = 0x01;
    private static final int MODIFIER_CTRL = 0x02;
    private static final int MODIFIER_ALT = 0x04;
    private static final int MODIFIER_META = 0x08;

    private static final int TOUCH_EVENT_DOWN = 0x01;
    private static final int TOUCH_EVENT_UP = 0x02;
    private static final int TOUCH_EVENT_MOVE = 0x03;
    private static final int TOUCH_EVENT_CANCEL = 0x04;

    private static final float DRAG_THRESHOLD_PX = 16f;
    private static final float MIN_POINT_STEP_PX = 4f;
    private static final int MAX_TRACKED_POINTS = 64;
    private static final long TAP_DURATION_MS = 30L;
    private static final long MIN_SWIPE_DURATION_MS = 80L;
    private static final long MAX_SWIPE_DURATION_MS = 600L;
    private static final long SCROLL_DURATION_MS = 180L;

    private static volatile PiuLinkHostInputService instance;

    private final Object stateLock = new Object();
    private int screenWidth = 1080;
    private int screenHeight = 1920;
    private float cursorX = 540f;
    private float cursorY = 960f;

    private boolean leftButtonDown = false;
    private float dragStartX = 0f;
    private float dragStartY = 0f;
    private long dragStartTimeMs = 0L;
    private final List<float[]> dragPoints = new ArrayList<>();

    private final SparseArray<TouchTrack> activeTouches = new SparseArray<>();

    private static final class TouchTrack {
        final float startX;
        final float startY;
        final long startTimeMs;
        final List<float[]> points = new ArrayList<>();

        TouchTrack(float x, float y, long nowMs) {
            this.startX = x;
            this.startY = y;
            this.startTimeMs = nowMs;
            this.points.add(new float[] { x, y });
        }
    }

    public static PiuLinkHostInputService getInstance() {
        return instance;
    }

    public static boolean isServiceEnabled(Context context) {
        if (instance != null) {
            return true;
        }
        if (context == null) {
            return false;
        }
        try {
            int enabled = Settings.Secure.getInt(
                    context.getContentResolver(),
                    Settings.Secure.ACCESSIBILITY_ENABLED,
                    0);
            if (enabled != 1) {
                return false;
            }
            String enabledServices = Settings.Secure.getString(
                    context.getContentResolver(),
                    Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES);
            if (TextUtils.isEmpty(enabledServices)) {
                return false;
            }
            ComponentName expected = new ComponentName(context, PiuLinkHostInputService.class);
            String fullName = expected.flattenToString();
            String shortName = expected.flattenToShortString();
            TextUtils.SimpleStringSplitter splitter = new TextUtils.SimpleStringSplitter(':');
            splitter.setString(enabledServices);
            while (splitter.hasNext()) {
                String entry = splitter.next();
                if (entry.equalsIgnoreCase(fullName) || entry.equalsIgnoreCase(shortName)) {
                    return true;
                }
            }
        } catch (Throwable t) {
            Log.w(TAG, "Failed to query accessibility service status", t);
        }
        return false;
    }

    public static void openAccessibilitySettings(Context context) {
        if (context == null) {
            return;
        }
        try {
            Intent intent = new Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS);
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            context.startActivity(intent);
        } catch (Throwable t) {
            Log.e(TAG, "Failed to open accessibility settings", t);
        }
    }

    @Override
    protected void onServiceConnected() {
        super.onServiceConnected();
        instance = this;
        DisplayMetrics dm = getResources().getDisplayMetrics();
        if (dm != null && dm.widthPixels > 0 && dm.heightPixels > 0) {
            updateScreenSize(dm.widthPixels, dm.heightPixels);
            synchronized (stateLock) {
                cursorX = screenWidth / 2f;
                cursorY = screenHeight / 2f;
            }
        }
        Log.i(TAG, "PiuLinkHostInputService connected (" + screenWidth + "x" + screenHeight + ")");
    }

    @Override
    public void onAccessibilityEvent(AccessibilityEvent event) {
        // Input injection service does not need to process accessibility events.
    }

    @Override
    public void onInterrupt() {
        // No-op.
    }

    @Override
    public boolean onUnbind(Intent intent) {
        if (instance == this) {
            instance = null;
        }
        return super.onUnbind(intent);
    }

    @Override
    public void onDestroy() {
        if (instance == this) {
            instance = null;
        }
        super.onDestroy();
    }

    public void updateScreenSize(int width, int height) {
        if (width <= 0 || height <= 0) {
            return;
        }
        synchronized (stateLock) {
            screenWidth = width;
            screenHeight = height;
            cursorX = clamp(cursorX, 0f, Math.max(0, screenWidth - 1));
            cursorY = clamp(cursorY, 0f, Math.max(0, screenHeight - 1));
        }
    }

    public void handleMouseAbs(int x, int y, int refW, int refH) {
        synchronized (stateLock) {
            float mappedX;
            float mappedY;
            if (refW > 0 && refH > 0) {
                mappedX = ((float) x / (float) refW) * screenWidth;
                mappedY = ((float) y / (float) refH) * screenHeight;
            } else {
                mappedX = x;
                mappedY = y;
            }
            cursorX = clamp(mappedX, 0f, Math.max(0, screenWidth - 1));
            cursorY = clamp(mappedY, 0f, Math.max(0, screenHeight - 1));
            if (leftButtonDown) {
                appendTrackedPoint(dragPoints, cursorX, cursorY);
            }
        }
    }

    public void handleMouseRel(int dx, int dy) {
        synchronized (stateLock) {
            cursorX = clamp(cursorX + dx, 0f, Math.max(0, screenWidth - 1));
            cursorY = clamp(cursorY + dy, 0f, Math.max(0, screenHeight - 1));
            if (leftButtonDown) {
                appendTrackedPoint(dragPoints, cursorX, cursorY);
            }
        }
    }

    public void handleMouseButton(boolean down, int button) {
        if (button == MOUSE_BUTTON_LEFT) {
            List<float[]> swipeSnapshot = null;
            float tapX = 0f;
            float tapY = 0f;
            boolean doTap = false;
            long swipeDurationMs = MIN_SWIPE_DURATION_MS;

            synchronized (stateLock) {
                if (down) {
                    leftButtonDown = true;
                    dragStartX = cursorX;
                    dragStartY = cursorY;
                    dragStartTimeMs = SystemClock.uptimeMillis();
                    dragPoints.clear();
                    dragPoints.add(new float[] { cursorX, cursorY });
                } else if (leftButtonDown) {
                    leftButtonDown = false;
                    float dx = cursorX - dragStartX;
                    float dy = cursorY - dragStartY;
                    float dist = (float) Math.hypot(dx, dy);
                    if (dist < DRAG_THRESHOLD_PX) {
                        doTap = true;
                        tapX = cursorX;
                        tapY = cursorY;
                    } else {
                        appendTrackedPoint(dragPoints, cursorX, cursorY);
                        swipeSnapshot = new ArrayList<>(dragPoints);
                        long elapsed = SystemClock.uptimeMillis() - dragStartTimeMs;
                        swipeDurationMs = Math.max(MIN_SWIPE_DURATION_MS, Math.min(MAX_SWIPE_DURATION_MS, elapsed));
                    }
                    dragPoints.clear();
                }
            }

            if (doTap) {
                dispatchTap(tapX, tapY, TAP_DURATION_MS);
            } else if (swipeSnapshot != null && swipeSnapshot.size() >= 2) {
                dispatchPathGesture(swipeSnapshot, swipeDurationMs);
            }
        } else if (button == MOUSE_BUTTON_RIGHT) {
            if (!down) {
                performGlobalAction(GLOBAL_ACTION_BACK);
            }
        } else if (button == MOUSE_BUTTON_MIDDLE) {
            if (!down) {
                performGlobalAction(GLOBAL_ACTION_HOME);
            }
        }
    }

    public void handleMouseScroll(int clicks) {
        if (clicks == 0) {
            return;
        }
        float x;
        float startY;
        float endY;
        synchronized (stateLock) {
            x = (cursorX > 0f && cursorX < screenWidth) ? cursorX : screenWidth / 2f;
            float centerY = (cursorY > 0f && cursorY < screenHeight) ? cursorY : screenHeight / 2f;
            float distance = Math.min(screenHeight * 0.30f, Math.max(120f, Math.abs(clicks) * 140f));
            float half = distance / 2f;
            float minY = screenHeight * 0.1f;
            float maxY = screenHeight * 0.9f;
            if (clicks > 0) {
                // Scroll up: swipe finger downward
                startY = clamp(centerY - half, minY, maxY);
                endY = clamp(centerY + half, minY, maxY);
            } else {
                // Scroll down: swipe finger upward
                startY = clamp(centerY + half, minY, maxY);
                endY = clamp(centerY - half, minY, maxY);
            }
        }

        if (Math.abs(endY - startY) < 4f) {
            return;
        }
        List<float[]> pts = new ArrayList<>(2);
        pts.add(new float[] { x, startY });
        pts.add(new float[] { x, endY });
        dispatchPathGesture(pts, SCROLL_DURATION_MS);
    }

    public void handleKeyEvent(int vkCode, boolean down, int modifiers) {
        if (!down) {
            return;
        }

        if (vkCode == 0x1B) { // ESC
            performGlobalAction(GLOBAL_ACTION_BACK);
            return;
        }
        if (vkCode == 0x5B || vkCode == 0x5C || vkCode == 0x24) { // Win / Home
            performGlobalAction(GLOBAL_ACTION_HOME);
            return;
        }
        if (vkCode == 0x09 && (modifiers & MODIFIER_ALT) != 0) { // Alt+Tab
            performGlobalAction(GLOBAL_ACTION_RECENTS);
            return;
        }
        if (vkCode == 0x08) { // Backspace
            deleteLastCharacterInFocusedNode();
            return;
        }
        if (vkCode == 0x0D) { // Enter
            performEnterInFocusedNode();
            return;
        }

        boolean hasControlModifier = (modifiers & (MODIFIER_CTRL | MODIFIER_ALT | MODIFIER_META)) != 0;
        if (!hasControlModifier && vkCode >= 0x20 && vkCode <= 0x7E) {
            char ch = mapPrintableVk(vkCode, (modifiers & MODIFIER_SHIFT) != 0);
            if (ch != 0) {
                handleTextInput(String.valueOf(ch));
            }
        }
    }

    public void handleTextInput(String text) {
        if (text == null || text.isEmpty()) {
            return;
        }
        AccessibilityNodeInfo node = findFocusedEditableNode();
        if (node == null) {
            return;
        }
        try {
            String existing = getEditableText(node);
            String updated = existing + text;
            applyNodeText(node, updated);
        } finally {
            recycleQuietly(node);
        }
    }

    public void handleTouch(int pointerId, int eventType, float normX, float normY) {
        float px;
        float py;
        synchronized (stateLock) {
            px = clamp(normX * screenWidth, 0f, Math.max(0, screenWidth - 1));
            py = clamp(normY * screenHeight, 0f, Math.max(0, screenHeight - 1));
        }

        if (eventType == TOUCH_EVENT_DOWN) {
            synchronized (stateLock) {
                activeTouches.put(pointerId, new TouchTrack(px, py, SystemClock.uptimeMillis()));
            }
        } else if (eventType == TOUCH_EVENT_MOVE) {
            synchronized (stateLock) {
                TouchTrack track = activeTouches.get(pointerId);
                if (track != null) {
                    appendTrackedPoint(track.points, px, py);
                }
            }
        } else if (eventType == TOUCH_EVENT_UP) {
            TouchTrack track;
            synchronized (stateLock) {
                track = activeTouches.get(pointerId);
                activeTouches.remove(pointerId);
            }
            if (track == null) {
                dispatchTap(px, py, TAP_DURATION_MS);
                return;
            }
            float dist = (float) Math.hypot(px - track.startX, py - track.startY);
            if (dist < DRAG_THRESHOLD_PX) {
                dispatchTap(px, py, TAP_DURATION_MS);
            } else {
                appendTrackedPoint(track.points, px, py);
                long elapsed = SystemClock.uptimeMillis() - track.startTimeMs;
                long duration = Math.max(MIN_SWIPE_DURATION_MS, Math.min(MAX_SWIPE_DURATION_MS, elapsed));
                dispatchPathGesture(track.points, duration);
            }
        } else if (eventType == TOUCH_EVENT_CANCEL) {
            synchronized (stateLock) {
                activeTouches.remove(pointerId);
            }
        }
    }

    private void deleteLastCharacterInFocusedNode() {
        AccessibilityNodeInfo node = findFocusedEditableNode();
        if (node == null) {
            return;
        }
        try {
            String existing = getEditableText(node);
            if (existing.isEmpty()) {
                return;
            }
            int newLen = existing.length() - 1;
            if (newLen > 0 && Character.isLowSurrogate(existing.charAt(newLen))
                    && Character.isHighSurrogate(existing.charAt(newLen - 1))) {
                newLen--;
            }
            applyNodeText(node, existing.substring(0, newLen));
        } finally {
            recycleQuietly(node);
        }
    }

    private void performEnterInFocusedNode() {
        AccessibilityNodeInfo node = findFocusedEditableNode();
        if (node == null) {
            return;
        }
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                boolean handled = node.performAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_IME_ENTER.getId());
                if (handled) {
                    return;
                }
            }
            if (node.isMultiLine()) {
                String existing = getEditableText(node);
                applyNodeText(node, existing + "\n");
            }
        } finally {
            recycleQuietly(node);
        }
    }

    private AccessibilityNodeInfo findFocusedEditableNode() {
        try {
            AccessibilityNodeInfo node = findFocus(AccessibilityNodeInfo.FOCUS_INPUT);
            if (node == null) {
                return null;
            }
            if (!node.isEditable()) {
                recycleQuietly(node);
                return null;
            }
            return node;
        } catch (Throwable t) {
            Log.w(TAG, "findFocus failed", t);
            return null;
        }
    }

    private static String getEditableText(AccessibilityNodeInfo node) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && node.isShowingHintText()) {
            return "";
        }
        CharSequence cs = node.getText();
        return cs != null ? cs.toString() : "";
    }

    private static void applyNodeText(AccessibilityNodeInfo node, String text) {
        Bundle args = new Bundle();
        args.putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, text);
        node.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args);

        Bundle sel = new Bundle();
        sel.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, text.length());
        sel.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, text.length());
        node.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, sel);
    }

    private void dispatchTap(float x, float y, long durationMs) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.N) {
            return;
        }
        Path path = new Path();
        path.moveTo(x, y);
        GestureDescription.StrokeDescription stroke =
                new GestureDescription.StrokeDescription(path, 0L, Math.max(1L, durationMs));
        GestureDescription gesture = new GestureDescription.Builder()
                .addStroke(stroke)
                .build();
        try {
            dispatchGesture(gesture, null, null);
        } catch (Throwable t) {
            Log.w(TAG, "dispatchTap failed", t);
        }
    }

    private void dispatchPathGesture(List<float[]> points, long durationMs) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.N || points == null || points.isEmpty()) {
            return;
        }
        Path path = new Path();
        float[] first = points.get(0);
        path.moveTo(first[0], first[1]);
        for (int i = 1; i < points.size(); i++) {
            float[] pt = points.get(i);
            path.lineTo(pt[0], pt[1]);
        }
        GestureDescription.StrokeDescription stroke =
                new GestureDescription.StrokeDescription(path, 0L, Math.max(1L, durationMs));
        GestureDescription gesture = new GestureDescription.Builder()
                .addStroke(stroke)
                .build();
        try {
            dispatchGesture(gesture, null, null);
        } catch (Throwable t) {
            Log.w(TAG, "dispatchPathGesture failed", t);
        }
    }

    private static void appendTrackedPoint(List<float[]> list, float x, float y) {
        if (list.isEmpty()) {
            list.add(new float[] { x, y });
            return;
        }
        float[] last = list.get(list.size() - 1);
        if (Math.hypot(x - last[0], y - last[1]) < MIN_POINT_STEP_PX) {
            return;
        }
        if (list.size() >= MAX_TRACKED_POINTS) {
            list.set(list.size() - 1, new float[] { x, y });
        } else {
            list.add(new float[] { x, y });
        }
    }

    private static char mapPrintableVk(int vkCode, boolean shift) {
        if (vkCode == 0x20) {
            return ' ';
        }
        if (vkCode >= 'A' && vkCode <= 'Z') {
            return shift ? (char) vkCode : (char) (vkCode + ('a' - 'A'));
        }
        if (vkCode >= '0' && vkCode <= '9') {
            if (!shift) {
                return (char) vkCode;
            }
            switch (vkCode) {
                case '0': return ')';
                case '1': return '!';
                case '2': return '@';
                case '3': return '#';
                case '4': return '$';
                case '5': return '%';
                case '6': return '^';
                case '7': return '&';
                case '8': return '*';
                case '9': return '(';
                default: return (char) vkCode;
            }
        }
        switch (vkCode) {
            case 0xBA: return shift ? ':' : ';';
            case 0xBB: return shift ? '+' : '=';
            case 0xBC: return shift ? '<' : ',';
            case 0xBD: return shift ? '_' : '-';
            case 0xBE: return shift ? '>' : '.';
            case 0xBF: return shift ? '?' : '/';
            case 0xC0: return shift ? '~' : '`';
            case 0xDB: return shift ? '{' : '[';
            case 0xDC: return shift ? '|' : '\\';
            case 0xDD: return shift ? '}' : ']';
            case 0xDE: return shift ? '"' : '\'';
            default: return 0;
        }
    }

    private static float clamp(float value, float min, float max) {
        if (max < min) {
            return min;
        }
        return Math.max(min, Math.min(max, value));
    }

    @SuppressWarnings("deprecation")
    private static void recycleQuietly(AccessibilityNodeInfo node) {
        if (node == null) {
            return;
        }
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            try {
                node.recycle();
            } catch (Throwable ignored) {
            }
        }
    }
}
