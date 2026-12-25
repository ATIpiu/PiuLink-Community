package com.limelight.piulink.host;

import android.accessibilityservice.AccessibilityService;
import android.accessibilityservice.GestureDescription;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.graphics.Path;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.SystemClock;
import android.provider.Settings;
import android.text.TextUtils;
import android.util.DisplayMetrics;
import android.util.Log;
import android.util.SparseArray;
import android.view.View;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityNodeInfo;

import java.util.ArrayList;
import java.util.List;

/**
 * AccessibilityService providing real-time continuous pointer drag, long-press, multi-touch
 * pinch/zoom, wheel scroll, system navigation, and cursor-aware keyboard/clipboard editing
 * when Android is acting as a PiuLink Host.
 */
public final class PiuLinkHostInputService extends AccessibilityService {
    private static final String TAG = "PiuLinkHostInputService";

    private static final int MOUSE_BUTTON_LEFT = 1;
    private static final int MOUSE_BUTTON_MIDDLE = 2;
    private static final int MOUSE_BUTTON_RIGHT = 3;
    private static final int MOUSE_BUTTON_X1 = 4;

    private static final int MODIFIER_SHIFT = 0x01;
    private static final int MODIFIER_CTRL = 0x02;
    private static final int MODIFIER_ALT = 0x04;
    private static final int MODIFIER_META = 0x08;

    private static final int TOUCH_EVENT_DOWN = 0x01;
    private static final int TOUCH_EVENT_UP = 0x02;
    private static final int TOUCH_EVENT_MOVE = 0x03;
    private static final int TOUCH_EVENT_CANCEL = 0x04;

    private static final float TAP_SLOP_PX = 10f;
    private static final long HOLD_START_DELAY_MS = 115L;
    private static final long CONTINUOUS_SLICE_MS = 42L;
    private static final long FINISH_SLICE_MS = 16L;
    private static final long TAP_DURATION_MS = 28L;
    private static final long SCROLL_DURATION_MS = 160L;

    private static volatile PiuLinkHostInputService instance;

    private final Object stateLock = new Object();
    private HandlerThread gestureThread;
    private Handler gestureHandler;

    private int screenWidth = 1080;
    private int screenHeight = 1920;
    private int canvasWidth = 1080;
    private int canvasHeight = 1920;
    private float cursorX = 540f;
    private float cursorY = 960f;

    // Continuous mouse drag / long-press state (API 26+ willContinue chaining)
    private boolean leftButtonDown = false;
    private float downStartX = 0f;
    private float downStartY = 0f;
    private float strokeLastX = 0f;
    private float strokeLastY = 0f;
    private boolean mouseContinuousActive = false;
    private boolean mouseFinishPending = false;
    private GestureDescription.StrokeDescription liveMouseStroke = null;
    private int mouseSessionToken = 0;

    // Multi-touch simultaneous continuous state
    private final SparseArray<LiveTouchSlot> touchSlots = new SparseArray<>();
    private boolean multiTouchLoopActive = false;

    private volatile boolean lastEditableFocus = false;

    private static final class LiveTouchSlot {
        final int pointerId;
        float lastX;
        float lastY;
        float targetX;
        float targetY;
        boolean upRequested;
        boolean cancelRequested;
        GestureDescription.StrokeDescription stroke;

        LiveTouchSlot(int pointerId, float x, float y) {
            this.pointerId = pointerId;
            this.lastX = x;
            this.lastY = y;
            this.targetX = x;
            this.targetY = y;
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
        synchronized (stateLock) {
            if (gestureThread == null) {
                gestureThread = new HandlerThread("PiuLink-HostGesture");
                gestureThread.start();
                gestureHandler = new Handler(gestureThread.getLooper());
            }
        }
        instance = this;
        DisplayMetrics dm = getResources().getDisplayMetrics();
        if (dm != null && dm.widthPixels > 0 && dm.heightPixels > 0) {
            updateScreenSize(dm.widthPixels, dm.heightPixels);
            synchronized (stateLock) {
                cursorX = screenWidth / 2f;
                cursorY = screenHeight / 2f;
            }
        }
        refreshEditableFocusHint();
        Log.i(TAG, "PiuLinkHostInputService connected (" + screenWidth + "x" + screenHeight + ")");
    }

    @Override
    public void onAccessibilityEvent(AccessibilityEvent event) {
        if (event == null) {
            return;
        }
        int type = event.getEventType();
        if (type == AccessibilityEvent.TYPE_VIEW_FOCUSED
                || type == AccessibilityEvent.TYPE_WINDOW_STATE_CHANGED) {
            refreshEditableFocusHint();
        }
    }

    @Override
    public void onInterrupt() {
        resetContinuousStates();
    }

    @Override
    public boolean onUnbind(Intent intent) {
        resetContinuousStates();
        if (instance == this) {
            instance = null;
        }
        shutdownGestureThread();
        return super.onUnbind(intent);
    }

    @Override
    public void onDestroy() {
        resetContinuousStates();
        if (instance == this) {
            instance = null;
        }
        shutdownGestureThread();
        super.onDestroy();
    }

    private void shutdownGestureThread() {
        HandlerThread ht;
        synchronized (stateLock) {
            ht = gestureThread;
            gestureThread = null;
            gestureHandler = null;
        }
        if (ht != null) {
            try {
                ht.quitSafely();
            } catch (Throwable ignored) {
            }
        }
    }

    private void resetContinuousStates() {
        synchronized (stateLock) {
            leftButtonDown = false;
            mouseContinuousActive = false;
            mouseFinishPending = false;
            liveMouseStroke = null;
            mouseSessionToken++;
            touchSlots.clear();
            multiTouchLoopActive = false;
        }
    }

    public boolean isEditableTextFocused() {
        AccessibilityNodeInfo node = findFocusedEditableNode();
        if (node != null) {
            recycleQuietly(node);
            lastEditableFocus = true;
            return true;
        }
        lastEditableFocus = false;
        return false;
    }

    private void refreshEditableFocusHint() {
        boolean active = isEditableTextFocused();
        if (HostNativeBridge.isLoaded()) {
            HostNativeBridge.setTextFocus(active);
        }
    }

    public void updateScreenSize(int width, int height) {
        updateDisplayGeometry(width, height, width, height);
    }

    public void updateDisplayGeometry(int width, int height, int encodedCanvasWidth, int encodedCanvasHeight) {
        if (width <= 0 || height <= 0) {
            return;
        }
        synchronized (stateLock) {
            screenWidth = width;
            screenHeight = height;
            canvasWidth = encodedCanvasWidth > 0 ? encodedCanvasWidth : width;
            canvasHeight = encodedCanvasHeight > 0 ? encodedCanvasHeight : height;
            cursorX = clamp(cursorX, 0f, Math.max(0, screenWidth - 1));
            cursorY = clamp(cursorY, 0f, Math.max(0, screenHeight - 1));
        }
    }

    /**
     * Maps normalized [0..1] stream canvas coordinates onto the physical Android display,
     * accounting for {@code VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR} letterboxing when the device
     * rotates mid-stream without tearing down the active encoder canvas.
     */
    private float[] mapNormalizedCanvasToScreenLocked(float normX, float normY) {
        float sw = Math.max(1, screenWidth);
        float sh = Math.max(1, screenHeight);
        float cw = Math.max(1, canvasWidth);
        float ch = Math.max(1, canvasHeight);

        float scale = Math.min(cw / sw, ch / sh);
        float drawnW = Math.max(1f, sw * scale);
        float drawnH = Math.max(1f, sh * scale);
        float offsetX = (cw - drawnW) * 0.5f;
        float offsetY = (ch - drawnH) * 0.5f;

        float cx = normX * cw;
        float cy = normY * ch;
        float px = ((cx - offsetX) / drawnW) * sw;
        float py = ((cy - offsetY) / drawnH) * sh;
        return new float[] {
                clamp(px, 0f, Math.max(0f, sw - 1f)),
                clamp(py, 0f, Math.max(0f, sh - 1f))
        };
    }

    public void handleMouseAbs(int x, int y, int refW, int refH) {
        boolean shouldStartDragNow = false;
        int token = 0;
        synchronized (stateLock) {
            if (refW > 0 && refH > 0) {
                float[] pt = mapNormalizedCanvasToScreenLocked(
                        (float) x / (float) refW,
                        (float) y / (float) refH);
                cursorX = pt[0];
                cursorY = pt[1];
            } else {
                cursorX = clamp(x, 0f, Math.max(0, screenWidth - 1));
                cursorY = clamp(y, 0f, Math.max(0, screenHeight - 1));
            }
            if (leftButtonDown && !mouseContinuousActive
                    && Math.hypot(cursorX - downStartX, cursorY - downStartY) >= TAP_SLOP_PX) {
                shouldStartDragNow = true;
                token = mouseSessionToken;
            }
        }
        if (shouldStartDragNow) {
            beginContinuousMouseStroke(token);
        }
    }

    public void handleMouseRel(int dx, int dy) {
        boolean shouldStartDragNow = false;
        int token = 0;
        synchronized (stateLock) {
            cursorX = clamp(cursorX + dx, 0f, Math.max(0, screenWidth - 1));
            cursorY = clamp(cursorY + dy, 0f, Math.max(0, screenHeight - 1));
            if (leftButtonDown && !mouseContinuousActive
                    && Math.hypot(cursorX - downStartX, cursorY - downStartY) >= TAP_SLOP_PX) {
                shouldStartDragNow = true;
                token = mouseSessionToken;
            }
        }
        if (shouldStartDragNow) {
            beginContinuousMouseStroke(token);
        }
    }

    public void handleMouseButton(boolean down, int button) {
        if (button == MOUSE_BUTTON_LEFT) {
            if (down) {
                final int token;
                Handler handler;
                synchronized (stateLock) {
                    if (leftButtonDown) {
                        return;
                    }
                    leftButtonDown = true;
                    downStartX = cursorX;
                    downStartY = cursorY;
                    mouseSessionToken++;
                    token = mouseSessionToken;
                    handler = gestureHandler;
                }
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && handler != null) {
                    handler.postDelayed(() -> beginContinuousMouseStroke(token), HOLD_START_DELAY_MS);
                }
            } else {
                boolean quickTap = false;
                float tapX = 0f;
                float tapY = 0f;
                synchronized (stateLock) {
                    if (!leftButtonDown) {
                        return;
                    }
                    leftButtonDown = false;
                    mouseSessionToken++;
                    if (!mouseContinuousActive) {
                        quickTap = true;
                        tapX = cursorX;
                        tapY = cursorY;
                    } else {
                        mouseFinishPending = true;
                    }
                }
                if (quickTap) {
                    dispatchTap(tapX, tapY, TAP_DURATION_MS);
                }
            }
        } else if (button == MOUSE_BUTTON_RIGHT || button == MOUSE_BUTTON_X1) {
            if (!down) {
                performGlobalAction(GLOBAL_ACTION_BACK);
            }
        } else if (button == MOUSE_BUTTON_MIDDLE) {
            if (!down) {
                performGlobalAction(GLOBAL_ACTION_HOME);
            }
        }
    }

    private void beginContinuousMouseStroke(int expectedToken) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            return;
        }
        float startX;
        float startY;
        float targetX;
        float targetY;
        Handler handler;
        synchronized (stateLock) {
            if (!leftButtonDown || mouseContinuousActive || mouseSessionToken != expectedToken) {
                return;
            }
            if (touchSlots.size() > 0 && multiTouchLoopActive) {
                return;
            }
            mouseContinuousActive = true;
            mouseFinishPending = false;
            startX = downStartX;
            startY = downStartY;
            targetX = cursorX;
            targetY = cursorY;
            strokeLastX = targetX;
            strokeLastY = targetY;
            handler = gestureHandler;
        }

        Path path = buildSegmentPath(startX, startY, targetX, targetY);
        GestureDescription.StrokeDescription stroke =
                new GestureDescription.StrokeDescription(path, 0L, CONTINUOUS_SLICE_MS, true);
        synchronized (stateLock) {
            liveMouseStroke = stroke;
        }
        GestureDescription gesture = new GestureDescription.Builder().addStroke(stroke).build();
        boolean dispatched = safeDispatchGesture(gesture, new GestureResultCallback() {
            @Override
            public void onCompleted(GestureDescription gestureDescription) {
                continueOrFinishMouseStroke();
            }

            @Override
            public void onCancelled(GestureDescription gestureDescription) {
                clearMouseContinuousState();
            }
        }, handler);
        if (!dispatched) {
            clearMouseContinuousState();
        }
    }

    private void continueOrFinishMouseStroke() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            clearMouseContinuousState();
            return;
        }
        GestureDescription.StrokeDescription prevStroke;
        float fromX;
        float fromY;
        float toX;
        float toY;
        boolean keepGoing;
        Handler handler;
        synchronized (stateLock) {
            prevStroke = liveMouseStroke;
            if (!mouseContinuousActive || prevStroke == null) {
                clearMouseContinuousState();
                return;
            }
            fromX = strokeLastX;
            fromY = strokeLastY;
            toX = cursorX;
            toY = cursorY;
            strokeLastX = toX;
            strokeLastY = toY;
            keepGoing = leftButtonDown && !mouseFinishPending;
            handler = gestureHandler;
        }

        Path seg = buildSegmentPath(fromX, fromY, toX, toY);
        long sliceMs = keepGoing ? CONTINUOUS_SLICE_MS : FINISH_SLICE_MS;
        GestureDescription.StrokeDescription nextStroke;
        try {
            nextStroke = prevStroke.continueStroke(seg, 0L, sliceMs, keepGoing);
        } catch (Throwable t) {
            Log.w(TAG, "continueStroke failed", t);
            clearMouseContinuousState();
            return;
        }

        if (!keepGoing) {
            clearMouseContinuousState();
            GestureDescription fin = new GestureDescription.Builder().addStroke(nextStroke).build();
            safeDispatchGesture(fin, null, handler);
            return;
        }

        synchronized (stateLock) {
            liveMouseStroke = nextStroke;
        }
        GestureDescription cont = new GestureDescription.Builder().addStroke(nextStroke).build();
        boolean dispatched = safeDispatchGesture(cont, new GestureResultCallback() {
            @Override
            public void onCompleted(GestureDescription gestureDescription) {
                continueOrFinishMouseStroke();
            }

            @Override
            public void onCancelled(GestureDescription gestureDescription) {
                clearMouseContinuousState();
            }
        }, handler);
        if (!dispatched) {
            clearMouseContinuousState();
        }
    }

    private void clearMouseContinuousState() {
        synchronized (stateLock) {
            mouseContinuousActive = false;
            mouseFinishPending = false;
            liveMouseStroke = null;
        }
    }

    public void handleTouch(int pointerId, int eventType, float normX, float normY) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            if (eventType == TOUCH_EVENT_UP) {
                float px;
                float py;
                synchronized (stateLock) {
                    float[] pt = mapNormalizedCanvasToScreenLocked(normX, normY);
                    px = pt[0];
                    py = pt[1];
                }
                dispatchTap(px, py, TAP_DURATION_MS);
            }
            return;
        }

        boolean shouldKickLoop = false;
        synchronized (stateLock) {
            float[] pt = mapNormalizedCanvasToScreenLocked(normX, normY);
            float px = pt[0];
            float py = pt[1];

            if (eventType == TOUCH_EVENT_DOWN) {
                LiveTouchSlot slot = new LiveTouchSlot(pointerId, px, py);
                touchSlots.put(pointerId, slot);
                if (!multiTouchLoopActive && !mouseContinuousActive) {
                    multiTouchLoopActive = true;
                    shouldKickLoop = true;
                }
            } else if (eventType == TOUCH_EVENT_MOVE) {
                LiveTouchSlot slot = touchSlots.get(pointerId);
                if (slot != null) {
                    slot.targetX = px;
                    slot.targetY = py;
                }
            } else if (eventType == TOUCH_EVENT_UP) {
                LiveTouchSlot slot = touchSlots.get(pointerId);
                if (slot != null) {
                    slot.targetX = px;
                    slot.targetY = py;
                    slot.upRequested = true;
                }
            } else if (eventType == TOUCH_EVENT_CANCEL) {
                LiveTouchSlot slot = touchSlots.get(pointerId);
                if (slot != null) {
                    slot.cancelRequested = true;
                    slot.upRequested = true;
                }
            }
        }

        if (shouldKickLoop) {
            advanceMultiTouchLoop();
        }
    }

    private void advanceMultiTouchLoop() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            return;
        }
        GestureDescription.Builder builder = new GestureDescription.Builder();
        int strokeCount = 0;
        boolean anyContinuing = false;
        Handler handler;

        synchronized (stateLock) {
            handler = gestureHandler;
            if (touchSlots.size() == 0) {
                multiTouchLoopActive = false;
                return;
            }
            List<Integer> toRemove = new ArrayList<>();
            int maxStrokes = GestureDescription.getMaxStrokeCount();
            for (int i = 0; i < touchSlots.size() && strokeCount < maxStrokes; i++) {
                LiveTouchSlot slot = touchSlots.valueAt(i);
                if (slot.cancelRequested && slot.stroke == null) {
                    toRemove.add(slot.pointerId);
                    continue;
                }
                boolean willContinue = !slot.upRequested;
                long sliceMs = willContinue ? CONTINUOUS_SLICE_MS : FINISH_SLICE_MS;
                Path path = buildSegmentPath(slot.lastX, slot.lastY, slot.targetX, slot.targetY);
                slot.lastX = slot.targetX;
                slot.lastY = slot.targetY;
                try {
                    GestureDescription.StrokeDescription next = (slot.stroke == null)
                            ? new GestureDescription.StrokeDescription(path, 0L, sliceMs, willContinue)
                            : slot.stroke.continueStroke(path, 0L, sliceMs, willContinue);
                    slot.stroke = next;
                    builder.addStroke(next);
                    strokeCount++;
                    if (willContinue) {
                        anyContinuing = true;
                    } else {
                        toRemove.add(slot.pointerId);
                    }
                } catch (Throwable t) {
                    Log.w(TAG, "Multi-touch stroke build failed", t);
                    toRemove.add(slot.pointerId);
                }
            }
            for (Integer id : toRemove) {
                touchSlots.remove(id);
            }
            if (strokeCount == 0) {
                multiTouchLoopActive = false;
                return;
            }
        }

        final boolean loopContinues = anyContinuing;
        boolean ok = safeDispatchGesture(builder.build(), new GestureResultCallback() {
            @Override
            public void onCompleted(GestureDescription gestureDescription) {
                if (loopContinues) {
                    advanceMultiTouchLoop();
                } else {
                    boolean more;
                    synchronized (stateLock) {
                        more = touchSlots.size() > 0;
                        if (!more) {
                            multiTouchLoopActive = false;
                        }
                    }
                    if (more) {
                        advanceMultiTouchLoop();
                    }
                }
            }

            @Override
            public void onCancelled(GestureDescription gestureDescription) {
                synchronized (stateLock) {
                    touchSlots.clear();
                    multiTouchLoopActive = false;
                }
            }
        }, handler);
        if (!ok) {
            synchronized (stateLock) {
                touchSlots.clear();
                multiTouchLoopActive = false;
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
                startY = clamp(centerY - half, minY, maxY);
                endY = clamp(centerY + half, minY, maxY);
            } else {
                startY = clamp(centerY + half, minY, maxY);
                endY = clamp(centerY - half, minY, maxY);
            }
        }

        if (Math.abs(endY - startY) < 4f) {
            return;
        }
        Path path = buildSegmentPath(x, startY, x, endY);
        GestureDescription.StrokeDescription stroke =
                new GestureDescription.StrokeDescription(path, 0L, SCROLL_DURATION_MS);
        safeDispatchGesture(new GestureDescription.Builder().addStroke(stroke).build(), null, gestureHandler);
    }

    public void handleKeyEvent(int vkCode, boolean down, int modifiers) {
        if (!down) {
            return;
        }

        boolean shift = (modifiers & MODIFIER_SHIFT) != 0;
        boolean ctrl = (modifiers & MODIFIER_CTRL) != 0;
        boolean alt = (modifiers & MODIFIER_ALT) != 0;
        boolean meta = (modifiers & MODIFIER_META) != 0;

        // Global system actions
        if (vkCode == 0x1B) { // ESC
            performGlobalAction(GLOBAL_ACTION_BACK);
            return;
        }
        if (vkCode == 0x5B || vkCode == 0x5C) { // Win / Command key
            performGlobalAction(GLOBAL_ACTION_HOME);
            return;
        }
        if (vkCode == 0x24 && !isEditableTextFocused()) { // Home key outside text input
            performGlobalAction(GLOBAL_ACTION_HOME);
            return;
        }
        if (vkCode == 0x09 && alt) { // Alt+Tab
            performGlobalAction(GLOBAL_ACTION_RECENTS);
            return;
        }
        if (vkCode == 0x72 || (vkCode == 'N' && meta)) { // F3 / Win+N -> Notifications
            performGlobalAction(GLOBAL_ACTION_NOTIFICATIONS);
            return;
        }

        // Ctrl / Cmd editing shortcuts
        if ((ctrl || meta) && !alt) {
            switch (vkCode) {
                case 'A':
                    selectAllInFocusedNode();
                    return;
                case 'C':
                    copyFromFocusedNode(false);
                    return;
                case 'X':
                    copyFromFocusedNode(true);
                    return;
                case 'V':
                    pasteIntoFocusedNode();
                    return;
                default:
                    break;
            }
        }

        // Navigation & editing keys
        switch (vkCode) {
            case 0x08: // Backspace
                deleteInFocusedNode(true);
                return;
            case 0x2E: // Delete
                deleteInFocusedNode(false);
                return;
            case 0x0D: // Enter
                performEnterInFocusedNode();
                return;
            case 0x09: // Tab / Shift+Tab
                moveFocus(shift ? View.FOCUS_BACKWARD : View.FOCUS_FORWARD);
                return;
            case 0x25: // Left Arrow
                if (!moveCursorInFocusedNode(-1, shift)) {
                    moveFocus(View.FOCUS_LEFT);
                }
                return;
            case 0x27: // Right Arrow
                if (!moveCursorInFocusedNode(1, shift)) {
                    moveFocus(View.FOCUS_RIGHT);
                }
                return;
            case 0x26: // Up Arrow
                if (!moveFocus(View.FOCUS_UP)) {
                    handleMouseScroll(1);
                }
                return;
            case 0x28: // Down Arrow
                if (!moveFocus(View.FOCUS_DOWN)) {
                    handleMouseScroll(-1);
                }
                return;
            case 0x24: // Home inside editable box
                moveCursorToBoundary(true, shift);
                return;
            case 0x23: // End inside editable box
                moveCursorToBoundary(false, shift);
                return;
            case 0x21: // Page Up
                handleMouseScroll(3);
                return;
            case 0x22: // Page Down
                handleMouseScroll(-3);
                return;
            default:
                break;
        }

        if (!ctrl && !alt && !meta) {
            char ch = mapPrintableVk(vkCode, shift);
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
            int[] sel = getClampedSelection(node, existing.length());
            String updated = existing.substring(0, sel[0]) + text + existing.substring(sel[1]);
            int nextCursor = sel[0] + text.length();
            applyNodeTextAndSelection(node, updated, nextCursor, nextCursor);
        } finally {
            recycleQuietly(node);
        }
    }

    private void deleteInFocusedNode(boolean backward) {
        AccessibilityNodeInfo node = findFocusedEditableNode();
        if (node == null) {
            return;
        }
        try {
            String existing = getEditableText(node);
            if (existing.isEmpty()) {
                return;
            }
            int[] sel = getClampedSelection(node, existing.length());
            if (sel[0] < sel[1]) {
                String updated = existing.substring(0, sel[0]) + existing.substring(sel[1]);
                applyNodeTextAndSelection(node, updated, sel[0], sel[0]);
                return;
            }
            if (backward) {
                if (sel[0] <= 0) {
                    return;
                }
                int cutStart;
                try {
                    cutStart = existing.offsetByCodePoints(sel[0], -1);
                } catch (IndexOutOfBoundsException e) {
                    cutStart = sel[0] - 1;
                }
                String updated = existing.substring(0, cutStart) + existing.substring(sel[0]);
                applyNodeTextAndSelection(node, updated, cutStart, cutStart);
            } else {
                if (sel[0] >= existing.length()) {
                    return;
                }
                int cutEnd;
                try {
                    cutEnd = existing.offsetByCodePoints(sel[0], 1);
                } catch (IndexOutOfBoundsException e) {
                    cutEnd = sel[0] + 1;
                }
                String updated = existing.substring(0, sel[0]) + existing.substring(cutEnd);
                applyNodeTextAndSelection(node, updated, sel[0], sel[0]);
            }
        } finally {
            recycleQuietly(node);
        }
    }

    private boolean moveCursorInFocusedNode(int codePointDelta, boolean extendSelection) {
        AccessibilityNodeInfo node = findFocusedEditableNode();
        if (node == null) {
            return false;
        }
        try {
            String existing = getEditableText(node);
            int len = existing.length();
            int rawStart = node.getTextSelectionStart();
            int rawEnd = node.getTextSelectionEnd();
            int anchor = (rawStart >= 0 && rawStart <= len) ? rawStart : len;
            int active = (rawEnd >= 0 && rawEnd <= len) ? rawEnd : anchor;
            if (!extendSelection && anchor != active) {
                int target = codePointDelta < 0 ? Math.min(anchor, active) : Math.max(anchor, active);
                setSelectionOnly(node, target, target);
                return true;
            }
            int nextActive = active;
            try {
                nextActive = existing.offsetByCodePoints(active, codePointDelta);
            } catch (IndexOutOfBoundsException e) {
                nextActive = codePointDelta < 0 ? 0 : len;
            }
            if (extendSelection) {
                setSelectionOnly(node, anchor, nextActive);
            } else {
                setSelectionOnly(node, nextActive, nextActive);
            }
            return true;
        } finally {
            recycleQuietly(node);
        }
    }

    private void moveCursorToBoundary(boolean toStart, boolean extendSelection) {
        AccessibilityNodeInfo node = findFocusedEditableNode();
        if (node == null) {
            return;
        }
        try {
            String existing = getEditableText(node);
            int len = existing.length();
            int target = toStart ? 0 : len;
            if (extendSelection) {
                int rawStart = node.getTextSelectionStart();
                int anchor = (rawStart >= 0 && rawStart <= len) ? rawStart : len;
                setSelectionOnly(node, anchor, target);
            } else {
                setSelectionOnly(node, target, target);
            }
        } finally {
            recycleQuietly(node);
        }
    }

    private void selectAllInFocusedNode() {
        AccessibilityNodeInfo node = findFocusedEditableNode();
        if (node == null) {
            return;
        }
        try {
            String existing = getEditableText(node);
            setSelectionOnly(node, 0, existing.length());
        } finally {
            recycleQuietly(node);
        }
    }

    private void copyFromFocusedNode(boolean cut) {
        AccessibilityNodeInfo node = findFocusedEditableNode();
        if (node == null) {
            return;
        }
        try {
            int action = cut ? AccessibilityNodeInfo.ACTION_CUT : AccessibilityNodeInfo.ACTION_COPY;
            if (node.performAction(action)) {
                return;
            }
            String existing = getEditableText(node);
            int[] sel = getClampedSelection(node, existing.length());
            if (sel[0] < sel[1]) {
                String slice = existing.substring(sel[0], sel[1]);
                ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
                if (cm != null) {
                    cm.setPrimaryClip(ClipData.newPlainText("PiuLink", slice));
                }
                if (cut) {
                    String updated = existing.substring(0, sel[0]) + existing.substring(sel[1]);
                    applyNodeTextAndSelection(node, updated, sel[0], sel[0]);
                }
            }
        } finally {
            recycleQuietly(node);
        }
    }

    private void pasteIntoFocusedNode() {
        AccessibilityNodeInfo node = findFocusedEditableNode();
        if (node == null) {
            return;
        }
        try {
            if (node.performAction(AccessibilityNodeInfo.ACTION_PASTE)) {
                return;
            }
            ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
            if (cm != null && cm.hasPrimaryClip()) {
                ClipData clip = cm.getPrimaryClip();
                if (clip != null && clip.getItemCount() > 0) {
                    CharSequence cs = clip.getItemAt(0).coerceToText(this);
                    if (cs != null && cs.length() > 0) {
                        String paste = cs.toString();
                        String existing = getEditableText(node);
                        int[] sel = getClampedSelection(node, existing.length());
                        String updated = existing.substring(0, sel[0]) + paste + existing.substring(sel[1]);
                        int next = sel[0] + paste.length();
                        applyNodeTextAndSelection(node, updated, next, next);
                    }
                }
            }
        } finally {
            recycleQuietly(node);
        }
    }

    private boolean moveFocus(int direction) {
        AccessibilityNodeInfo current = null;
        AccessibilityNodeInfo next = null;
        try {
            current = findFocus(AccessibilityNodeInfo.FOCUS_INPUT);
            if (current == null) {
                current = getRootInActiveWindow();
            }
            if (current == null) {
                return false;
            }
            next = current.focusSearch(direction);
            if (next != null) {
                return next.performAction(AccessibilityNodeInfo.ACTION_FOCUS)
                        || next.performAction(AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS);
            }
            return false;
        } catch (Throwable t) {
            return false;
        } finally {
            recycleQuietly(next);
            recycleQuietly(current);
        }
    }

    private void performEnterInFocusedNode() {
        AccessibilityNodeInfo node = findFocusedEditableNode();
        if (node == null) {
            AccessibilityNodeInfo focused = null;
            try {
                focused = findFocus(AccessibilityNodeInfo.FOCUS_INPUT);
                if (focused != null && focused.isClickable()) {
                    focused.performAction(AccessibilityNodeInfo.ACTION_CLICK);
                }
            } catch (Throwable ignored) {
            } finally {
                recycleQuietly(focused);
            }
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
                int[] sel = getClampedSelection(node, existing.length());
                String updated = existing.substring(0, sel[0]) + "\n" + existing.substring(sel[1]);
                int next = sel[0] + 1;
                applyNodeTextAndSelection(node, updated, next, next);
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

    private static int[] getClampedSelection(AccessibilityNodeInfo node, int textLen) {
        int rawStart = node.getTextSelectionStart();
        int rawEnd = node.getTextSelectionEnd();
        if (rawStart < 0 || rawEnd < 0) {
            return new int[] { textLen, textLen };
        }
        int lo = Math.max(0, Math.min(textLen, Math.min(rawStart, rawEnd)));
        int hi = Math.max(0, Math.min(textLen, Math.max(rawStart, rawEnd)));
        return new int[] { lo, hi };
    }

    private static void applyNodeTextAndSelection(AccessibilityNodeInfo node, String text, int selStart, int selEnd) {
        Bundle args = new Bundle();
        args.putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, text);
        node.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args);
        setSelectionOnly(node, selStart, selEnd);
    }

    private static void setSelectionOnly(AccessibilityNodeInfo node, int selStart, int selEnd) {
        Bundle sel = new Bundle();
        sel.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, Math.max(0, selStart));
        sel.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, Math.max(0, selEnd));
        node.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, sel);
    }

    private static Path buildSegmentPath(float x0, float y0, float x1, float y1) {
        Path path = new Path();
        path.moveTo(x0, y0);
        if (Math.hypot(x1 - x0, y1 - y0) >= 0.5f) {
            path.lineTo(x1, y1);
        }
        return path;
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
        safeDispatchGesture(gesture, null, gestureHandler);
    }

    private boolean safeDispatchGesture(
            GestureDescription gesture,
            GestureResultCallback callback,
            Handler handler) {
        try {
            return dispatchGesture(gesture, callback, handler);
        } catch (Throwable t) {
            Log.w(TAG, "dispatchGesture failed", t);
            return false;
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
        // Numpad 0..9 and operators
        if (!shift && vkCode >= 0x60 && vkCode <= 0x69) {
            return (char) ('0' + (vkCode - 0x60));
        }
        switch (vkCode) {
            case 0x6A: return '*';
            case 0x6B: return '+';
            case 0x6D: return '-';
            case 0x6E: return '.';
            case 0x6F: return '/';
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
