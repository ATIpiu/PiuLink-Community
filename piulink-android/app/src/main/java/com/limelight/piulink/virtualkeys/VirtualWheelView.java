package com.limelight.piulink.virtualkeys;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.DashPathEffect;
import android.graphics.Paint;
import android.graphics.RectF;
import android.graphics.Typeface;
import android.view.HapticFeedbackConstants;
import android.view.MotionEvent;
import android.view.View;

/**
 * UU-style 8-direction WASD / Arrow virtual wheel view.
 * Multi-touch safe: tracks a single pointer ID and ignores touches outside its circle.
 */
public final class VirtualWheelView extends View {
    public interface EditListener {
        void onSelected(VirtualKeyItem item);
        void onDragged(VirtualKeyItem item, float newXPercent, float newYPercent);
        void onResized(VirtualKeyItem item, float newSizeDp);
        void onEditGestureFinished(VirtualKeyItem item);
    }

    private final VirtualKeyItem item;
    private final VirtualKeyInputDispatcher dispatcher;
    private final int upVk;
    private final int downVk;
    private final int leftVk;
    private final int rightVk;
    private final String upLabel;
    private final String downLabel;
    private final String leftLabel;
    private final String rightLabel;

    private boolean editMode;
    private boolean selected;
    private EditListener editListener;

    private int activePointerId = MotionEvent.INVALID_POINTER_ID;
    private VirtualKeyDirection.State activeState = VirtualKeyDirection.State.NONE;
    private float knobOffsetX;
    private float knobOffsetY;

    // Edit drag / resize tracking
    private int dragPointerId = MotionEvent.INVALID_POINTER_ID;
    private boolean resizingInEdit;
    private float dragStartRawX;
    private float dragStartRawY;
    private float dragStartXPercent;
    private float dragStartYPercent;
    private float resizeStartSizeDp;

    private final Paint bgPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint ringPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint editBorderPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint sectorPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint innerRingPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint knobFillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint knobStrokePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint textPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final RectF arcBounds = new RectF();

    public VirtualWheelView(Context context, VirtualKeyItem item, VirtualKeyInputDispatcher dispatcher) {
        super(context);
        this.item = item;
        this.dispatcher = dispatcher;
        boolean arrow = VirtualKeyItem.TYPE_ARROW_WHEEL.equals(item.type);
        this.upVk = arrow ? 0x26 : 0x57;    // VK_UP : VK_W
        this.leftVk = arrow ? 0x25 : 0x41;  // VK_LEFT : VK_A
        this.downVk = arrow ? 0x28 : 0x53;  // VK_DOWN : VK_S
        this.rightVk = arrow ? 0x27 : 0x44; // VK_RIGHT : VK_D
        this.upLabel = arrow ? "↑" : "W";
        this.leftLabel = arrow ? "←" : "A";
        this.downLabel = arrow ? "↓" : "S";
        this.rightLabel = arrow ? "→" : "D";

        setFocusable(false);
        setClickable(false);

        bgPaint.setStyle(Paint.Style.FILL);
        bgPaint.setColor(0x66151820);

        ringPaint.setStyle(Paint.Style.STROKE);
        ringPaint.setStrokeWidth(dp(1.5f));
        ringPaint.setColor(0x88E5ECF5);

        editBorderPaint.setStyle(Paint.Style.STROKE);
        editBorderPaint.setStrokeWidth(dp(2f));
        editBorderPaint.setPathEffect(new DashPathEffect(new float[]{dp(6), dp(4)}, 0));

        sectorPaint.setStyle(Paint.Style.FILL);
        sectorPaint.setColor(0x557CC4FF);

        innerRingPaint.setStyle(Paint.Style.STROKE);
        innerRingPaint.setStrokeWidth(dp(1f));
        innerRingPaint.setColor(0x38FFFFFF);

        knobFillPaint.setStyle(Paint.Style.FILL);
        knobStrokePaint.setStyle(Paint.Style.STROKE);
        knobStrokePaint.setStrokeWidth(dp(1.5f));

        textPaint.setTextAlign(Paint.Align.CENTER);
        textPaint.setTypeface(Typeface.create(Typeface.SANS_SERIF, Typeface.BOLD));
    }

    public VirtualKeyItem getItem() {
        return item;
    }

    public void setEditMode(boolean editMode) {
        if (this.editMode != editMode) {
            this.editMode = editMode;
            releaseActiveDirections();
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

    public void releaseActiveDirections() {
        applyDirectionState(VirtualKeyDirection.State.NONE);
        activePointerId = MotionEvent.INVALID_POINTER_ID;
        knobOffsetX = 0f;
        knobOffsetY = 0f;
        invalidate();
    }

    @Override
    protected void onDraw(Canvas canvas) {
        super.onDraw(canvas);
        float w = getWidth();
        float h = getHeight();
        if (w <= 0 || h <= 0) return;

        float cx = w * 0.5f;
        float cy = h * 0.5f;
        float radius = Math.min(w, h) * 0.5f - dp(3f);
        if (radius <= 0) return;

        canvas.drawCircle(cx, cy, radius, bgPaint);

        // Draw active quadrant arcs matching pressed directions
        arcBounds.set(cx - radius, cy - radius, cx + radius, cy + radius);
        if (activeState.up) canvas.drawArc(arcBounds, 225f, 90f, true, sectorPaint);
        if (activeState.right) canvas.drawArc(arcBounds, 315f, 90f, true, sectorPaint);
        if (activeState.down) canvas.drawArc(arcBounds, 45f, 90f, true, sectorPaint);
        if (activeState.left) canvas.drawArc(arcBounds, 135f, 90f, true, sectorPaint);

        // Inner deadzone ring
        canvas.drawCircle(cx, cy, radius * VirtualKeyDirection.DEADZONE_RATIO, innerRingPaint);

        // Outer border
        if (editMode) {
            editBorderPaint.setColor(selected ? 0xFFF4C77B : 0xAA7CC4FF);
            canvas.drawCircle(cx, cy, radius, editBorderPaint);
        } else {
            ringPaint.setColor(activeState.isIdle() ? 0x80DDE5F0 : 0xDD8ED0FF);
            canvas.drawCircle(cx, cy, radius, ringPaint);
        }

        // Cardinal key labels (W / A / S / D or arrows)
        float labelRadius = radius * 0.66f;
        float labelSize = Math.max(dp(12f), radius * 0.21f);
        textPaint.setTextSize(labelSize);
        Paint.FontMetrics fm = textPaint.getFontMetrics();
        float baselineOffset = -(fm.ascent + fm.descent) * 0.5f;

        drawLabel(canvas, upLabel, cx, cy - labelRadius + baselineOffset, activeState.up);
        drawLabel(canvas, downLabel, cx, cy + labelRadius + baselineOffset, activeState.down);
        drawLabel(canvas, leftLabel, cx - labelRadius, cy + baselineOffset, activeState.left);
        drawLabel(canvas, rightLabel, cx + labelRadius, cy + baselineOffset, activeState.right);

        // Thumb knob
        float knobRadius = radius * 0.23f;
        boolean engaged = activePointerId != MotionEvent.INVALID_POINTER_ID;
        knobFillPaint.setColor(engaged ? 0xAA8ED0FF : 0x55FFFFFF);
        knobStrokePaint.setColor(engaged ? Color.WHITE : 0xAAFFFFFF);
        canvas.drawCircle(cx + knobOffsetX, cy + knobOffsetY, knobRadius, knobFillPaint);
        canvas.drawCircle(cx + knobOffsetX, cy + knobOffsetY, knobRadius, knobStrokePaint);

        String centerLabel = item.label;
        if (centerLabel != null && !centerLabel.trim().isEmpty()) {
            float nameSize = Math.max(dp(9f), Math.min(dp(14f), radius * 0.17f));
            textPaint.setTextSize(nameSize);
            float maxWidth = radius * 0.95f;
            float measured = textPaint.measureText(centerLabel);
            if (measured > maxWidth && measured > 0f) {
                textPaint.setTextSize(Math.max(dp(7f), nameSize * maxWidth / measured));
            }
            textPaint.setColor(0xEEFFFFFF);
            Paint.FontMetrics nameFm = textPaint.getFontMetrics();
            float nameBaseline = cy - (nameFm.ascent + nameFm.descent) * 0.5f;
            canvas.drawText(centerLabel, cx, nameBaseline, textPaint);
        }

        if (editMode && selected) {
            drawResizeHandle(canvas, w, h);
        }
    }

    private void drawResizeHandle(Canvas canvas, float w, float h) {
        float hr = dp(10f);
        float hx = w - hr - dp(1f);
        float hy = h - hr - dp(1f);
        knobFillPaint.setColor(0xFFF4C77B);
        knobStrokePaint.setColor(0xFF14161B);
        canvas.drawCircle(hx, hy, hr, knobFillPaint);
        canvas.drawCircle(hx, hy, hr, knobStrokePaint);
        float g = dp(3.8f);
        canvas.drawLine(hx - g, hy - g, hx + g, hy + g, knobStrokePaint);
        canvas.drawLine(hx + g * 0.1f, hy + g, hx + g, hy + g, knobStrokePaint);
        canvas.drawLine(hx + g, hy + g * 0.1f, hx + g, hy + g, knobStrokePaint);
    }

    private boolean isInResizeHandle(float x, float y) {
        if (!selected) return false;
        float w = getWidth();
        float h = getHeight();
        float hr = dp(18f);
        float hx = w - dp(11f);
        float hy = h - dp(11f);
        return Math.hypot(x - hx, y - hy) <= hr;
    }

    private void drawLabel(Canvas canvas, String text, float x, float y, boolean active) {
        textPaint.setColor(active ? Color.WHITE : 0xCCDEE6F2);
        canvas.drawText(text, x, y, textPaint);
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
        int action = event.getActionMasked();
        switch (action) {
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
                float dx = pointerCoordX(event, idx) - dragStartRawX;
                float dy = pointerCoordY(event, idx) - dragStartRawY;
                float nextX = dragStartXPercent + dx / parentW;
                float nextY = dragStartYPercent + dy / parentH;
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
        float cx = getWidth() * 0.5f;
        float cy = getHeight() * 0.5f;
        float radius = Math.min(getWidth(), getHeight()) * 0.5f - dp(3f);
        if (radius <= 0f) return false;

        int action = event.getActionMasked();
        switch (action) {
            case MotionEvent.ACTION_DOWN:
            case MotionEvent.ACTION_POINTER_DOWN: {
                if (activePointerId != MotionEvent.INVALID_POINTER_ID) {
                    return false;
                }
                int index = event.getActionIndex();
                float dx = event.getX(index) - cx;
                float dy = event.getY(index) - cy;
                if (Math.hypot(dx, dy) > radius) {
                    return false;
                }
                activePointerId = event.getPointerId(index);
                updateTouchVector(dx, dy, radius, true);
                return true;
            }

            case MotionEvent.ACTION_MOVE: {
                if (activePointerId == MotionEvent.INVALID_POINTER_ID) {
                    return false;
                }
                int index = event.findPointerIndex(activePointerId);
                if (index < 0) {
                    releaseActiveDirections();
                    return false;
                }
                float dx = event.getX(index) - cx;
                float dy = event.getY(index) - cy;
                updateTouchVector(dx, dy, radius, false);
                return true;
            }

            case MotionEvent.ACTION_UP:
            case MotionEvent.ACTION_POINTER_UP: {
                int index = event.getActionIndex();
                if (event.getPointerId(index) == activePointerId) {
                    releaseActiveDirections();
                    return true;
                }
                return false;
            }

            case MotionEvent.ACTION_CANCEL:
                if (activePointerId != MotionEvent.INVALID_POINTER_ID) {
                    releaseActiveDirections();
                    return true;
                }
                return false;

            default:
                return activePointerId != MotionEvent.INVALID_POINTER_ID;
        }
    }

    private void updateTouchVector(float dx, float dy, float radius, boolean initialDown) {
        float maxTravel = radius * 0.72f;
        double dist = Math.hypot(dx, dy);
        if (dist > maxTravel && dist > 0.0) {
            float scale = (float) (maxTravel / dist);
            knobOffsetX = dx * scale;
            knobOffsetY = dy * scale;
        } else {
            knobOffsetX = dx;
            knobOffsetY = dy;
        }

        VirtualKeyDirection.State next = VirtualKeyDirection.compute(dx, dy, radius);
        boolean changed = !next.equals(activeState);
        applyDirectionState(next);
        if (initialDown || (changed && !next.isIdle())) {
            performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY);
        }
        invalidate();
    }

    private void applyDirectionState(VirtualKeyDirection.State next) {
        if (next.equals(activeState)) {
            return;
        }
        // Release deactivated directions before pressing newly activated ones.
        if (activeState.up && !next.up) dispatcher.setKeyPressed(upVk, false);
        if (activeState.down && !next.down) dispatcher.setKeyPressed(downVk, false);
        if (activeState.left && !next.left) dispatcher.setKeyPressed(leftVk, false);
        if (activeState.right && !next.right) dispatcher.setKeyPressed(rightVk, false);

        if (!activeState.up && next.up) dispatcher.setKeyPressed(upVk, true);
        if (!activeState.down && next.down) dispatcher.setKeyPressed(downVk, true);
        if (!activeState.left && next.left) dispatcher.setKeyPressed(leftVk, true);
        if (!activeState.right && next.right) dispatcher.setKeyPressed(rightVk, true);

        activeState = next;
    }

    private float dp(float value) {
        return value * getResources().getDisplayMetrics().density;
    }
}
