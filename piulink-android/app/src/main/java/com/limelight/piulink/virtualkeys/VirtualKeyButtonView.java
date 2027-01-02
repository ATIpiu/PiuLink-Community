package com.limelight.piulink.virtualkeys;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.DashPathEffect;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.RectF;
import android.graphics.Typeface;
import android.graphics.drawable.Drawable;
import android.os.Handler;
import android.os.Looper;
import android.view.HapticFeedbackConstants;
import android.view.MotionEvent;
import android.view.View;

import com.limelight.R;
import com.limelight.nvstream.input.MouseButtonPacket;

/**
 * Single virtual key / mouse button / mouse scroll view with multi-touch pointer isolation,
 * optional toggle latch, and edit-mode dragging.
 */
public final class VirtualKeyButtonView extends View {
    private static final int BACKSPACE_KEYCODE = 0x08;
    private static final long BACKSPACE_REPEAT_DELAY_MS = 420L;
    private static final long BACKSPACE_REPEAT_INITIAL_INTERVAL_MS = 140L;
    private static final long BACKSPACE_REPEAT_MIN_INTERVAL_MS = 32L;
    private static final float BACKSPACE_REPEAT_ACCELERATION = 0.82f;

    public interface EditListener {
        void onSelected(VirtualKeyItem item);
        void onDragged(VirtualKeyItem item, float newXPercent, float newYPercent);
        void onResized(VirtualKeyItem item, float newSizeDp);
        void onEditGestureFinished(VirtualKeyItem item);
    }

    private final VirtualKeyItem item;
    private final VirtualKeyInputDispatcher dispatcher;
    private final VirtualScrollGesture scrollGesture = new VirtualScrollGesture();
    private final VirtualMouseDragGesture mouseDragGesture = new VirtualMouseDragGesture();
    private final Drawable scrollPadIcon;
    private final Handler repeatHandler = new Handler(Looper.getMainLooper());
    private long backspaceRepeatIntervalMs = BACKSPACE_REPEAT_INITIAL_INTERVAL_MS;
    private final Runnable backspaceRepeatRunnable = new Runnable() {
        @Override
        public void run() {
            if (!pressed || activePointerId == MotionEvent.INVALID_POINTER_ID
                    || !isAcceleratingBackspace()) {
                return;
            }
            sendAction(true);
            sendAction(false);
            backspaceRepeatIntervalMs = Math.max(BACKSPACE_REPEAT_MIN_INTERVAL_MS,
                    Math.round(backspaceRepeatIntervalMs * BACKSPACE_REPEAT_ACCELERATION));
            repeatHandler.postDelayed(this, backspaceRepeatIntervalMs);
        }
    };

    private boolean editMode;
    private boolean selected;
    private EditListener editListener;

    private int activePointerId = MotionEvent.INVALID_POINTER_ID;
    private boolean pressed;
    private boolean latched;
    private float lastScrollY;
    private boolean dragVisualTracked;
    private float dragVisualX;
    private float dragVisualY;

    private int dragPointerId = MotionEvent.INVALID_POINTER_ID;
    private boolean resizingInEdit;
    private float dragStartRawX;
    private float dragStartRawY;
    private float dragStartXPercent;
    private float dragStartYPercent;
    private float resizeStartSizeDp;

    private final Paint fillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint borderPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint editBorderPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint textPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint dotPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final RectF bounds = new RectF();
    private final Path dragRingPath = new Path();
    private final Path mouseClipPath = new Path();
    private final RectF mouseBody = new RectF();

    public VirtualKeyButtonView(Context context, VirtualKeyItem item, VirtualKeyInputDispatcher dispatcher) {
        super(context);
        this.item = item;
        this.dispatcher = dispatcher;
        this.scrollPadIcon = VirtualKeyItem.TYPE_SCROLL_PAD.equals(item.type)
                ? context.getDrawable(R.drawable.ic_vk_scroll_pad) : null;
        setFocusable(false);
        setClickable(false);

        fillPaint.setStyle(Paint.Style.FILL);
        borderPaint.setStyle(Paint.Style.STROKE);
        borderPaint.setStrokeWidth(dp(1.5f));

        editBorderPaint.setStyle(Paint.Style.STROKE);
        editBorderPaint.setStrokeWidth(dp(2f));
        editBorderPaint.setPathEffect(new DashPathEffect(new float[]{dp(5), dp(3)}, 0));

        textPaint.setTextAlign(Paint.Align.CENTER);
        textPaint.setTypeface(Typeface.create(Typeface.SANS_SERIF, Typeface.BOLD));

        dotPaint.setStyle(Paint.Style.FILL);
        dotPaint.setColor(0xFF9EE4A8);
    }

    public VirtualKeyItem getItem() {
        return item;
    }

    public void setEditMode(boolean editMode) {
        if (this.editMode != editMode) {
            this.editMode = editMode;
            releaseActiveInput();
            dragPointerId = MotionEvent.INVALID_POINTER_ID;
            invalidate();
        }
    }

    public void setSelectedInEdit(boolean selected) {
        if (this.selected != selected) {
            this.selected = selected;
            invalidate();
        }
    }

    public void setEditListener(EditListener listener) {
        this.editListener = listener;
    }

    public void releaseActiveInput() {
        stopBackspaceRepeat();
        if (pressed || latched) {
            if (isMouseDrag()) {
                if (pressed) {
                    sendAction(false);
                }
            } else if (isAcceleratingBackspace()) {
                // Accelerating Backspace sends balanced down+up pulses on press and each repeat.
            } else if (!item.toggle && pressed) {
                sendAction(false);
            } else if (item.toggle && latched) {
                sendAction(false);
            }
        }
        pressed = false;
        latched = false;
        activePointerId = MotionEvent.INVALID_POINTER_ID;
        scrollGesture.reset();
        mouseDragGesture.reset();
        dragVisualTracked = false;
        invalidate();
    }

    @Override
    protected void onDetachedFromWindow() {
        releaseActiveInput();
        super.onDetachedFromWindow();
    }

    @Override
    protected void onDraw(Canvas canvas) {
        super.onDraw(canvas);
        float w = getWidth();
        float h = getHeight();
        if (w <= 0 || h <= 0) return;

        float inset = dp(2.5f);
        bounds.set(inset, inset, w - inset, h - inset);
        float corner = Math.min(bounds.width(), bounds.height()) * 0.5f;

        boolean active = pressed || latched;
        if (isMouseDrag()) {
            drawMouseDragContent(canvas, w, h, active);
            if (editMode && selected) {
                drawResizeHandle(canvas, w, h);
            }
            return;
        }
        fillPaint.setColor(active ? 0x9965B5F6 : 0x6E171B24);
        canvas.drawRoundRect(bounds, corner, corner, fillPaint);

        if (isMouseButtonIcon() && !item.hasCustomLabel()) {
            if (editMode) {
                editBorderPaint.setColor(selected ? 0xFFF4C77B : 0xAA7CC4FF);
                canvas.drawRoundRect(bounds, corner, corner, editBorderPaint);
            }
            drawMouseButtonGlyph(canvas, w, h, active);
            if (editMode && selected) {
                drawResizeHandle(canvas, w, h);
            }
            return;
        }

        if (editMode) {
            editBorderPaint.setColor(selected ? 0xFFF4C77B : 0xAA7CC4FF);
            canvas.drawRoundRect(bounds, corner, corner, editBorderPaint);
        } else {
            borderPaint.setColor(active ? 0xFFEAF4FF : 0x85D7E1EE);
            canvas.drawRoundRect(bounds, corner, corner, borderPaint);
        }

        if (item.toggle) {
            dotPaint.setColor(latched ? 0xFF9EE4A8 : 0x55FFFFFF);
            canvas.drawCircle(w * 0.5f, h - dp(8f), dp(2.2f), dotPaint);
        }

        if (VirtualKeyItem.TYPE_SCROLL_PAD.equals(item.type) && scrollPadIcon != null) {
            drawScrollPadContent(canvas, w, h, active);
            return;
        }

        String text = item.label;
        float baseSize = text.length() <= 2 ? Math.min(w, h) * 0.34f
                : text.length() <= 4 ? Math.min(w, h) * 0.24f
                : Math.min(w, h) * 0.19f;
        float textSize = Math.max(dp(10f), Math.min(dp(18f), baseSize));
        textPaint.setTextSize(textSize);
        float maxTextWidth = w * 0.82f;
        float measured = textPaint.measureText(text);
        if (measured > maxTextWidth && measured > 0f) {
            textSize = Math.max(dp(7f), textSize * maxTextWidth / measured);
            textPaint.setTextSize(textSize);
        }
        textPaint.setColor(active ? Color.WHITE : 0xEEF0F4FA);
        Paint.FontMetrics fm = textPaint.getFontMetrics();
        float baseline = h * 0.5f - (fm.ascent + fm.descent) * 0.5f;
        canvas.drawText(text, w * 0.5f, baseline, textPaint);

        if (editMode && selected) {
            drawResizeHandle(canvas, w, h);
        }
    }

    private void drawMouseDragContent(Canvas canvas, float w, float h, boolean active) {
        float minDim = Math.min(w, h);
        float cx = w * 0.5f;
        float cy = h * 0.5f;
        float outerRadius = Math.max(0f, minDim * 0.5f - dp(2.5f));
        float knobRadius = minDim * 0.225f;
        float knobX = cx;
        float knobY = cy;
        if (active && dragVisualTracked) {
            float maxTravel = Math.max(0f, outerRadius - knobRadius - dp(3f));
            float dx = dragVisualX - cx;
            float dy = dragVisualY - cy;
            float distance = (float) Math.hypot(dx, dy);
            if (distance > maxTravel && distance > 0f) {
                float scale = maxTravel / distance;
                dx *= scale;
                dy *= scale;
            }
            knobX = cx + dx;
            knobY = cy + dy;
        }

        fillPaint.setColor(active ? 0x523C8CDB : 0x54171B24);
        canvas.drawCircle(cx, cy, outerRadius, fillPaint);

        editBorderPaint.setColor(editMode
                ? (selected ? 0xFFF4C77B : 0xAA7CC4FF)
                : (active ? 0xFFEAF4FF : 0x9AD7E1EE));
        dragRingPath.reset();
        dragRingPath.addCircle(cx, cy, outerRadius, Path.Direction.CW);
        canvas.drawPath(dragRingPath, editBorderPaint);

        fillPaint.setColor(active ? 0xF25AA9F2 : 0xD2252C3A);
        canvas.drawCircle(knobX, knobY, knobRadius, fillPaint);
        borderPaint.setColor(active ? 0xFFEAF4FF : 0xA6D7E1EE);
        borderPaint.setStrokeWidth(dp(1.2f));
        canvas.drawCircle(knobX, knobY, knobRadius, borderPaint);

        if (item.hasCustomLabel()) {
            drawKnobLabel(canvas, item.label.trim(), knobX, knobY, knobRadius, active);
        } else {
            float iconHeight = knobRadius * 1.18f;
            float iconWidth = iconHeight * 0.64f;
            drawMouseButtonIcon(canvas, knobX, knobY, iconWidth, iconHeight, active,
                    MouseButtonPacket.BUTTON_LEFT);
        }
        borderPaint.setStrokeWidth(dp(1.5f));
    }

    private void drawKnobLabel(Canvas canvas, String label, float cx, float cy,
                               float knobRadius, boolean active) {
        if (label == null || label.isEmpty()) return;
        float baseSize = label.length() <= 2 ? knobRadius * 1.0f
                : label.length() <= 4 ? knobRadius * 0.72f : knobRadius * 0.56f;
        float textSize = Math.max(dp(5f), Math.min(dp(11f), baseSize));
        textPaint.setTextSize(textSize);
        float maxTextWidth = knobRadius * 1.55f;
        float measured = textPaint.measureText(label);
        if (measured > maxTextWidth && measured > 0f) {
            textSize = Math.max(dp(4f), textSize * maxTextWidth / measured);
            textPaint.setTextSize(textSize);
        }
        textPaint.setColor(active ? Color.WHITE : 0xEEF0F4FA);
        Paint.FontMetrics fm = textPaint.getFontMetrics();
        float baseline = cy - (fm.ascent + fm.descent) * 0.5f;
        canvas.drawText(label, cx, baseline, textPaint);
    }

    private boolean isMouseButtonIcon() {
        if (!VirtualKeyItem.TYPE_MOUSE_BUTTON.equals(item.type)) return false;
        return item.mouseButton == MouseButtonPacket.BUTTON_LEFT
                || item.mouseButton == MouseButtonPacket.BUTTON_RIGHT
                || item.mouseButton == MouseButtonPacket.BUTTON_MIDDLE;
    }

    private void drawMouseButtonGlyph(Canvas canvas, float w, float h, boolean active) {
        float cx = w * 0.5f;
        float cy = h * 0.5f;
        float knobRadius = Math.min(w, h) * 0.42f;
        fillPaint.setColor(active ? 0xF25AA9F2 : 0xD2252C3A);
        canvas.drawCircle(cx, cy, knobRadius, fillPaint);
        borderPaint.setColor(active ? 0xFFEAF4FF : 0xA6D7E1EE);
        borderPaint.setStrokeWidth(dp(1.2f));
        canvas.drawCircle(cx, cy, knobRadius, borderPaint);

        float bodyHeight = knobRadius * 1.30f;
        float bodyWidth = bodyHeight * 0.72f;
        drawMouseButtonIcon(canvas, cx, cy, bodyWidth, bodyHeight, active, item.mouseButton);
        borderPaint.setStrokeWidth(dp(1.5f));
    }

    private void drawMouseButtonIcon(Canvas canvas, float cx, float cy,
                                     float bodyWidth, float bodyHeight,
                                     boolean active, byte button) {
        mouseBody.set(cx - bodyWidth * 0.5f, cy - bodyHeight * 0.5f,
                cx + bodyWidth * 0.5f, cy + bodyHeight * 0.5f);
        float radius = bodyWidth * 0.46f;
        float separatorY = mouseBody.top + bodyHeight * 0.43f;
        float strokeWidth = Math.max(dp(1.2f), bodyHeight * 0.07f);
        int color = active ? Color.WHITE : 0xFFEAF2FD;

        mouseClipPath.reset();
        mouseClipPath.addRoundRect(mouseBody, radius, radius, Path.Direction.CW);
        if (button == MouseButtonPacket.BUTTON_LEFT
                || button == MouseButtonPacket.BUTTON_RIGHT) {
            canvas.save();
            canvas.clipPath(mouseClipPath);
            fillPaint.setColor(color);
            if (button == MouseButtonPacket.BUTTON_LEFT) {
                canvas.drawRect(mouseBody.left, mouseBody.top,
                        cx - strokeWidth * 0.35f, separatorY, fillPaint);
            } else {
                canvas.drawRect(cx + strokeWidth * 0.35f, mouseBody.top,
                        mouseBody.right, separatorY, fillPaint);
            }
            canvas.restore();
        }

        borderPaint.setColor(color);
        borderPaint.setStrokeWidth(strokeWidth);
        canvas.drawRoundRect(mouseBody, radius, radius, borderPaint);
        canvas.drawLine(mouseBody.left, separatorY, mouseBody.right, separatorY, borderPaint);
        canvas.drawLine(cx, mouseBody.top, cx, separatorY, borderPaint);

        if (button == MouseButtonPacket.BUTTON_MIDDLE) {
            float wheelWidth = bodyWidth * 0.22f;
            float wheelHeight = bodyHeight * 0.31f;
            float wheelTop = mouseBody.top + bodyHeight * 0.105f;
            float wheelRadius = wheelWidth * 0.5f;
            fillPaint.setColor(color);
            canvas.drawRoundRect(cx - wheelWidth * 0.5f, wheelTop,
                    cx + wheelWidth * 0.5f, wheelTop + wheelHeight,
                    wheelRadius, wheelRadius, fillPaint);
        }
        borderPaint.setStrokeWidth(dp(1.5f));
    }

    private void drawResizeHandle(Canvas canvas, float w, float h) {
        float hr = dp(9f);
        float hx = w - hr - dp(1f);
        float hy = h - hr - dp(1f);
        fillPaint.setColor(0xFFF4C77B);
        borderPaint.setColor(0xFF14161B);
        canvas.drawCircle(hx, hy, hr, fillPaint);
        canvas.drawCircle(hx, hy, hr, borderPaint);
        float g = dp(3.3f);
        canvas.drawLine(hx - g, hy - g, hx + g, hy + g, borderPaint);
        canvas.drawLine(hx + g * 0.1f, hy + g, hx + g, hy + g, borderPaint);
        canvas.drawLine(hx + g, hy + g * 0.1f, hx + g, hy + g, borderPaint);
    }

    private boolean isInResizeHandle(float x, float y) {
        if (!selected) return false;
        float hr = Math.min(dp(17f), Math.min(getWidth(), getHeight()) * .28f);
        float hx = getWidth() - dp(10f);
        float hy = getHeight() - dp(10f);
        return Math.hypot(x - hx, y - hy) <= hr;
    }

    private void drawScrollPadContent(Canvas canvas, float w, float h, boolean active) {
        String label = item.label != null ? item.label.trim() : "";
        boolean defaultWheelWord = label.equals("滚轮") || label.equals("滾輪")
                || label.equalsIgnoreCase("Wheel");
        boolean hasLabel = !label.isEmpty()
                && (item.hasCustomLabel() || !defaultWheelWord);
        float minDim = Math.min(w, h);
        float iconSize = minDim * (hasLabel ? 0.50f : 0.62f);
        float iconCenterY = h * (hasLabel ? 0.42f : 0.5f);
        float left = (w - iconSize) * 0.5f;
        float top = iconCenterY - iconSize * 0.5f;
        scrollPadIcon.setBounds(Math.round(left), Math.round(top),
                Math.round(left + iconSize), Math.round(top + iconSize));
        scrollPadIcon.setAlpha(active ? 255 : 235);
        scrollPadIcon.draw(canvas);

        if (hasLabel) {
            float textSize = Math.max(dp(8f), Math.min(dp(11f), minDim * 0.16f));
            textPaint.setTextSize(textSize);
            float maxWidth = w * 0.78f;
            float measured = textPaint.measureText(label);
            if (measured > maxWidth && measured > 0f) {
                textPaint.setTextSize(Math.max(dp(6f), textSize * maxWidth / measured));
            }
            textPaint.setColor(active ? Color.WHITE : 0xEEF0F4FA);
            Paint.FontMetrics fm = textPaint.getFontMetrics();
            float baseline = h * 0.83f - (fm.ascent + fm.descent) * 0.5f;
            canvas.drawText(label, w * 0.5f, baseline, textPaint);
        }
    }

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        if (editMode) {
            return handleEditTouch(event);
        }
        return handlePlayTouch(event);
    }

    private float pointerCoordX(MotionEvent event, int pointerIndex) {
        return android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.Q
                ? event.getRawX(pointerIndex)
                : getX() + event.getX(pointerIndex);
    }

    private float pointerCoordY(MotionEvent event, int pointerIndex) {
        return android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.Q
                ? event.getRawY(pointerIndex)
                : getY() + event.getY(pointerIndex);
    }

    private boolean handleEditTouch(MotionEvent event) {
        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_DOWN:
                dragPointerId = event.getPointerId(0);
                dragStartRawX = pointerCoordX(event, 0);
                dragStartRawY = pointerCoordY(event, 0);
                dragStartXPercent = item.xPercent;
                dragStartYPercent = item.yPercent;
                resizeStartSizeDp = item.sizeDp;
                resizingInEdit = isInResizeHandle(event.getX(0), event.getY(0));
                if (editListener != null) {
                    editListener.onSelected(item);
                }
                return true;

            case MotionEvent.ACTION_MOVE: {
                int idx = event.findPointerIndex(dragPointerId);
                if (idx < 0) return false;
                if (resizingInEdit) {
                    float density = getResources().getDisplayMetrics().density;
                    if (density <= 0f) density = 1f;
                    float dx = pointerCoordX(event, idx) - dragStartRawX;
                    float dy = pointerCoordY(event, idx) - dragStartRawY;
                    float deltaDp = Math.max(dx, dy) / density;
                    if (editListener != null) {
                        editListener.onResized(item, resizeStartSizeDp + deltaDp);
                    }
                    return true;
                }
                View parent = (View) getParent();
                int parentW = parent != null ? parent.getWidth() : 0;
                int parentH = parent != null ? parent.getHeight() : 0;
                if (parentW <= 0 || parentH <= 0) return true;
                float nextX = dragStartXPercent + (pointerCoordX(event, idx) - dragStartRawX) / parentW;
                float nextY = dragStartYPercent + (pointerCoordY(event, idx) - dragStartRawY) / parentH;
                if (editListener != null) {
                    editListener.onDragged(item, nextX, nextY);
                }
                return true;
            }

            case MotionEvent.ACTION_UP:
            case MotionEvent.ACTION_CANCEL:
                if (dragPointerId != MotionEvent.INVALID_POINTER_ID && editListener != null) {
                    editListener.onEditGestureFinished(item);
                }
                dragPointerId = MotionEvent.INVALID_POINTER_ID;
                resizingInEdit = false;
                return true;

            case MotionEvent.ACTION_POINTER_UP:
                if (event.getPointerId(event.getActionIndex()) == dragPointerId) {
                    if (editListener != null) {
                        editListener.onEditGestureFinished(item);
                    }
                    dragPointerId = MotionEvent.INVALID_POINTER_ID;
                    resizingInEdit = false;
                }
                return true;

            default:
                return false;
        }
    }

    private boolean handlePlayTouch(MotionEvent event) {
        int action = event.getActionMasked();
        switch (action) {
            case MotionEvent.ACTION_DOWN:
            case MotionEvent.ACTION_POINTER_DOWN: {
                if (activePointerId != MotionEvent.INVALID_POINTER_ID) {
                    return false;
                }
                int index = event.getActionIndex();
                activePointerId = event.getPointerId(index);
                performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY);
                if (VirtualKeyItem.TYPE_MOUSE_SCROLL.equals(item.type)) {
                    pressed = true;
                    dispatcher.sendMouseScroll(item.scrollDelta);
                } else if (VirtualKeyItem.TYPE_SCROLL_PAD.equals(item.type)) {
                    pressed = true;
                    scrollGesture.reset();
                    lastScrollY = event.getY(index);
                } else if (isMouseDrag()) {
                    pressed = true;
                    mouseDragGesture.start(pointerCoordX(event, index), pointerCoordY(event, index));
                    dragVisualTracked = true;
                    dragVisualX = event.getX(index);
                    dragVisualY = event.getY(index);
                    sendAction(true);
                } else if (isAcceleratingBackspace()) {
                    pressed = true;
                    sendAction(true);
                    sendAction(false);
                    startBackspaceRepeat();
                } else if (item.toggle) {
                    latched = !latched;
                    pressed = true;
                    sendAction(latched);
                } else {
                    pressed = true;
                    sendAction(true);
                }
                invalidate();
                return true;
            }

            case MotionEvent.ACTION_UP:
            case MotionEvent.ACTION_POINTER_UP: {
                int index = event.getActionIndex();
                if (event.getPointerId(index) != activePointerId) {
                    return false;
                }
                activePointerId = MotionEvent.INVALID_POINTER_ID;
                stopBackspaceRepeat();
                if (VirtualKeyItem.TYPE_SCROLL_PAD.equals(item.type)) {
                    float y = event.getY(index);
                    float dy = y - lastScrollY;
                    lastScrollY = y;
                    byte clicks = scrollGesture.consume(dy, dp(VirtualScrollGesture.DEFAULT_STEP_DP));
                    if (clicks != 0) {
                        dispatcher.sendMouseScroll(clicks);
                    }
                    scrollGesture.reset();
                } else if (isMouseDrag()) {
                    if (mouseDragGesture.update(pointerCoordX(event, index), pointerCoordY(event, index))) {
                        dispatcher.sendMouseMove(mouseDragGesture.getDeltaX(), mouseDragGesture.getDeltaY());
                    }
                    mouseDragGesture.reset();
                    dragVisualTracked = false;
                    if (pressed) {
                        sendAction(false);
                    }
                } else if (isAcceleratingBackspace()) {
                    // Accelerating Backspace already sent balanced down+up pulses.
                } else if (!item.toggle && pressed && !VirtualKeyItem.TYPE_MOUSE_SCROLL.equals(item.type)) {
                    sendAction(false);
                }
                pressed = false;
                invalidate();
                return true;
            }

            case MotionEvent.ACTION_CANCEL:
                if (activePointerId == MotionEvent.INVALID_POINTER_ID) {
                    return false;
                }
                activePointerId = MotionEvent.INVALID_POINTER_ID;
                stopBackspaceRepeat();
                if (VirtualKeyItem.TYPE_SCROLL_PAD.equals(item.type)) {
                    scrollGesture.reset();
                } else if (isMouseDrag()) {
                    mouseDragGesture.reset();
                    dragVisualTracked = false;
                    if (pressed) {
                        sendAction(false);
                    }
                } else if (isAcceleratingBackspace()) {
                    // Accelerating Backspace already sent balanced down+up pulses.
                } else if (!item.toggle && pressed && !VirtualKeyItem.TYPE_MOUSE_SCROLL.equals(item.type)) {
                    sendAction(false);
                }
                pressed = false;
                invalidate();
                return true;

            case MotionEvent.ACTION_MOVE: {
                if (activePointerId == MotionEvent.INVALID_POINTER_ID) {
                    return false;
                }
                if (VirtualKeyItem.TYPE_SCROLL_PAD.equals(item.type)) {
                    int index = event.findPointerIndex(activePointerId);
                    if (index < 0) {
                        releaseActiveInput();
                        return false;
                    }
                    float y = event.getY(index);
                    float dy = y - lastScrollY;
                    lastScrollY = y;
                    byte clicks = scrollGesture.consume(dy, dp(VirtualScrollGesture.DEFAULT_STEP_DP));
                    if (clicks != 0) {
                        dispatcher.sendMouseScroll(clicks);
                    }
                } else if (isMouseDrag()) {
                    int index = event.findPointerIndex(activePointerId);
                    if (index < 0) {
                        releaseActiveInput();
                        return false;
                    }
                    dragVisualTracked = true;
                    dragVisualX = event.getX(index);
                    dragVisualY = event.getY(index);
                    if (mouseDragGesture.update(pointerCoordX(event, index), pointerCoordY(event, index))) {
                        dispatcher.sendMouseMove(mouseDragGesture.getDeltaX(), mouseDragGesture.getDeltaY());
                    }
                    invalidate();
                }
                return true;
            }

            default:
                return false;
        }
    }

    private void sendAction(boolean down) {
        if (VirtualKeyItem.TYPE_KEY.equals(item.type)) {
            dispatcher.setKeyComboPressed(item.vk, item.modifiers, down);
        } else if (VirtualKeyItem.TYPE_MOUSE_BUTTON.equals(item.type) || isMouseDrag()) {
            dispatcher.setMouseButtonPressed(item.mouseButton, down);
        }
    }

    private boolean isAcceleratingBackspace() {
        if (!VirtualKeyItem.TYPE_KEY.equals(item.type) || item.toggle || item.modifiers != 0) {
            return false;
        }
        return (item.vk & 0xFF) == BACKSPACE_KEYCODE;
    }

    private void startBackspaceRepeat() {
        stopBackspaceRepeat();
        backspaceRepeatIntervalMs = BACKSPACE_REPEAT_INITIAL_INTERVAL_MS;
        repeatHandler.postDelayed(backspaceRepeatRunnable, BACKSPACE_REPEAT_DELAY_MS);
    }

    private void stopBackspaceRepeat() {
        repeatHandler.removeCallbacks(backspaceRepeatRunnable);
    }

    private boolean isMouseDrag() {
        return VirtualKeyItem.TYPE_MOUSE_DRAG.equals(item.type);
    }

    private float dp(float value) {
        return value * getResources().getDisplayMetrics().density;
    }
}
