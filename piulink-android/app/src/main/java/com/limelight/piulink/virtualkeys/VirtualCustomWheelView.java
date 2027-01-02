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
import android.view.ViewGroup;
import android.widget.FrameLayout;

import com.limelight.R;

/**
 * Collapsible 8-direction custom virtual wheel.
 * Collapsed by default; pressing and holding expands it around the touch point and dragging into
 * one of the 8 sectors holds that slot's key until the finger is released.
 */
public final class VirtualCustomWheelView extends View {
    public interface EditListener {
        void onSelected(VirtualKeyItem item);
        void onEditGestureFinished(VirtualKeyItem item);
        void onDragged(VirtualKeyItem item, float newXPercent, float newYPercent);
    }

    private static final float EXPANDED_SCALE = 2.4f;
    private static final float SECTOR_HALF_ANGLE = 22.5f;
    private static final String[] DEFAULT_DIRECTION_LABELS = {"↑", "↗", "→", "↘", "↓", "↙", "←", "↖"};
    private static final float[] DIRECTION_COS = new float[8];
    private static final float[] DIRECTION_SIN = new float[8];

    static {
        for (int i = 0; i < 8; i++) {
            double rad = Math.toRadians(-90.0 + i * 45.0);
            DIRECTION_COS[i] = (float) Math.cos(rad);
            DIRECTION_SIN[i] = (float) Math.sin(rad);
        }
    }

    private final VirtualKeyItem item;
    private final VirtualKeyInputDispatcher dispatcher;

    private boolean editMode;
    private boolean selected;
    private EditListener editListener;

    private boolean expanded;
    private int activePointerId = MotionEvent.INVALID_POINTER_ID;
    private int activeDirection = VirtualKeyDirection.DIRECTION_NONE;
    private float downRawX;
    private float downRawY;
    private float knobOffsetX;
    private float knobOffsetY;

    private int dragPointerId = MotionEvent.INVALID_POINTER_ID;
    private float dragStartRawX;
    private float dragStartRawY;
    private float dragStartXPercent;
    private float dragStartYPercent;

    private final Paint fillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint ringPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint editBorderPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint sectorPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint innerRingPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint knobFillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint knobStrokePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint textPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final RectF arcBounds = new RectF();

    public VirtualCustomWheelView(Context context, VirtualKeyItem item, VirtualKeyInputDispatcher dispatcher) {
        super(context);
        this.item = item;
        this.dispatcher = dispatcher;
        setFocusable(false);
        setClickable(false);

        fillPaint.setStyle(Paint.Style.FILL);
        ringPaint.setStyle(Paint.Style.STROKE);
        ringPaint.setStrokeWidth(dp(1.5f));
        editBorderPaint.setStyle(Paint.Style.STROKE);
        editBorderPaint.setStrokeWidth(dp(2f));
        editBorderPaint.setPathEffect(new DashPathEffect(new float[]{dp(5), dp(3)}, 0));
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

    public boolean isExpanded() {
        return expanded;
    }

    public void refreshLayout() {
        applyExpandedLayout(expanded);
        if (expanded) {
            float radius = currentExpandedRadius();
            if (radius > 0f) {
                float maxTravel = radius * 0.72f;
                double dist = Math.hypot(knobOffsetX, knobOffsetY);
                if (dist > maxTravel && dist > 0.0) {
                    float scale = (float) (maxTravel / dist);
                    knobOffsetX *= scale;
                    knobOffsetY *= scale;
                }
            }
        }
        invalidate();
    }

    public void releaseActiveInput() {
        releaseDirection();
        activePointerId = MotionEvent.INVALID_POINTER_ID;
        knobOffsetX = 0f;
        knobOffsetY = 0f;
        if (expanded) {
            expanded = false;
            applyExpandedLayout(false);
        }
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
        if (expanded && !editMode) {
            drawExpanded(canvas, w, h);
        } else {
            drawCollapsed(canvas, w, h);
        }
    }

    private void drawCollapsed(Canvas canvas, float w, float h) {
        float cx = w * 0.5f;
        float cy = h * 0.5f;
        float radius = Math.min(w, h) * 0.5f - dp(2.5f);
        if (radius <= 0f) return;

        boolean active = activePointerId != MotionEvent.INVALID_POINTER_ID;
        fillPaint.setColor(active ? 0x9965B5F6 : 0x6E171B24);
        canvas.drawCircle(cx, cy, radius, fillPaint);

        if (editMode) {
            editBorderPaint.setColor(selected ? 0xFFF4C77B : 0xAA7CC4FF);
            canvas.drawCircle(cx, cy, radius, editBorderPaint);
        } else {
            ringPaint.setColor(active ? 0xFFEAF4FF : 0x85D7E1EE);
            canvas.drawCircle(cx, cy, radius, ringPaint);
        }

        String text = item.label;
        if (text == null || text.trim().isEmpty()) {
            text = getResources().getString(R.string.vk_wheel_default_label);
        }
        float baseSize = text.length() <= 2 ? radius * 0.62f
                : text.length() <= 4 ? radius * 0.46f
                : radius * 0.36f;
        float textSize = Math.max(dp(9f), Math.min(dp(18f), baseSize));
        textPaint.setTextSize(textSize);
        float maxTextWidth = radius * 1.55f;
        float measured = textPaint.measureText(text);
        if (measured > maxTextWidth && measured > 0f) {
            textPaint.setTextSize(Math.max(dp(7f), textSize * maxTextWidth / measured));
        }
        textPaint.setColor(active ? Color.WHITE : 0xEEF0F4FA);
        Paint.FontMetrics fm = textPaint.getFontMetrics();
        float baseline = cy - (fm.ascent + fm.descent) * 0.5f;
        canvas.drawText(text, cx, baseline, textPaint);
    }

    private void drawExpanded(Canvas canvas, float w, float h) {
        float cx = w * 0.5f;
        float cy = h * 0.5f;
        float radius = Math.min(w, h) * 0.5f - dp(3f);
        if (radius <= 0f) return;

        fillPaint.setColor(0xCC141820);
        canvas.drawCircle(cx, cy, radius, fillPaint);

        arcBounds.set(cx - radius, cy - radius, cx + radius, cy + radius);
        if (activeDirection != VirtualKeyDirection.DIRECTION_NONE) {
            float start = -90f + activeDirection * 45f - SECTOR_HALF_ANGLE;
            canvas.drawArc(arcBounds, start, SECTOR_HALF_ANGLE * 2f, true, sectorPaint);
        }

        canvas.drawCircle(cx, cy, radius * VirtualKeyDirection.DEADZONE_RATIO, innerRingPaint);
        ringPaint.setColor(activeDirection != VirtualKeyDirection.DIRECTION_NONE ? 0xDD8ED0FF : 0x88E5ECF5);
        canvas.drawCircle(cx, cy, radius, ringPaint);

        float labelRadius = radius * 0.66f;
        float baseLabelSize = Math.max(dp(11f), radius * 0.17f);
        float maxLabelWidth = labelRadius * 0.62f;
        for (int i = 0; i < VirtualKeyItem.WHEEL_SLOT_COUNT; i++) {
            VirtualKeySlot slot = item.getWheelSlot(i);
            boolean configured = slot != null && !slot.isEmpty();
            String text = configured && slot.label != null && !slot.label.trim().isEmpty()
                    ? slot.label
                    : DEFAULT_DIRECTION_LABELS[i];
            boolean active = i == activeDirection;
            textPaint.setTextSize(baseLabelSize);
            float measured = textPaint.measureText(text);
            if (measured > maxLabelWidth && measured > 0f) {
                textPaint.setTextSize(Math.max(dp(7f), baseLabelSize * maxLabelWidth / measured));
            }
            textPaint.setColor(active ? Color.WHITE : (configured ? 0xEEDEE6F2 : 0x66DEE6F2));
            Paint.FontMetrics fm = textPaint.getFontMetrics();
            float x = cx + DIRECTION_COS[i] * labelRadius;
            float y = cy + DIRECTION_SIN[i] * labelRadius;
            float baselineOffset = -(fm.ascent + fm.descent) * 0.5f;
            canvas.drawText(text, x, y + baselineOffset, textPaint);
        }

        float knobRadius = radius * 0.22f;
        boolean engaged = activePointerId != MotionEvent.INVALID_POINTER_ID;
        knobFillPaint.setColor(engaged ? 0xAA8ED0FF : 0x55FFFFFF);
        knobStrokePaint.setColor(engaged ? Color.WHITE : 0xAAFFFFFF);
        canvas.drawCircle(cx + knobOffsetX, cy + knobOffsetY, knobRadius, knobFillPaint);
        canvas.drawCircle(cx + knobOffsetX, cy + knobOffsetY, knobRadius, knobStrokePaint);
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
                if (editListener != null) {
                    editListener.onSelected(item);
                }
                return true;

            case MotionEvent.ACTION_MOVE: {
                int idx = event.findPointerIndex(dragPointerId);
                if (idx < 0) return false;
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
                finishDrag();
                return true;

            case MotionEvent.ACTION_POINTER_UP:
                if (event.getPointerId(event.getActionIndex()) == dragPointerId) finishDrag();
                return true;

            default:
                return false;
        }
    }

    private void finishDrag() {
        if (dragPointerId == MotionEvent.INVALID_POINTER_ID) return;
        dragPointerId = MotionEvent.INVALID_POINTER_ID;
        if (editListener != null) editListener.onEditGestureFinished(item);
    }

    private boolean handlePlayTouch(MotionEvent event) {
        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_DOWN:
            case MotionEvent.ACTION_POINTER_DOWN: {
                if (activePointerId != MotionEvent.INVALID_POINTER_ID) {
                    return false;
                }
                int index = event.getActionIndex();
                activePointerId = event.getPointerId(index);
                downRawX = pointerCoordX(event, index);
                downRawY = pointerCoordY(event, index);
                knobOffsetX = 0f;
                knobOffsetY = 0f;
                activeDirection = VirtualKeyDirection.DIRECTION_NONE;
                performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY);
                expand(true);
                invalidate();
                return true;
            }

            case MotionEvent.ACTION_MOVE: {
                if (activePointerId == MotionEvent.INVALID_POINTER_ID) {
                    return false;
                }
                int index = event.findPointerIndex(activePointerId);
                if (index < 0) {
                    releaseActiveInput();
                    return false;
                }
                float dx = pointerCoordX(event, index) - downRawX;
                float dy = pointerCoordY(event, index) - downRawY;
                updateVector(dx, dy);
                return true;
            }

            case MotionEvent.ACTION_UP:
            case MotionEvent.ACTION_POINTER_UP: {
                int index = event.getActionIndex();
                if (event.getPointerId(index) != activePointerId) {
                    return false;
                }
                float dx = pointerCoordX(event, index) - downRawX;
                float dy = pointerCoordY(event, index) - downRawY;
                updateVector(dx, dy);
                if (item.holdUntilRelease && activeDirection != VirtualKeyDirection.DIRECTION_NONE) {
                    tapSlot(activeDirection);
                }
                releaseActiveInput();
                return true;
            }

            case MotionEvent.ACTION_CANCEL:
                if (activePointerId == MotionEvent.INVALID_POINTER_ID) {
                    return false;
                }
                releaseActiveInput();
                return true;

            default:
                return activePointerId != MotionEvent.INVALID_POINTER_ID;
        }
    }

    private void expand(boolean expand) {
        if (expanded == expand) {
            return;
        }
        expanded = expand;
        applyExpandedLayout(expand);
        invalidate();
    }

    private void applyExpandedLayout(boolean expand) {
        View parent = (View) getParent();
        if (parent == null) return;
        int cw = parent.getWidth();
        int ch = parent.getHeight();
        if (cw <= 0 || ch <= 0) return;
        ViewGroup.LayoutParams raw = getLayoutParams();
        if (!(raw instanceof FrameLayout.LayoutParams)) return;
        FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) raw;
        int collapsedSize = Math.round(dp(item.sizeDp));
        int targetSize = expand ? Math.round(collapsedSize * EXPANDED_SCALE) : collapsedSize;
        targetSize = Math.max(collapsedSize, Math.min(targetSize, Math.min(cw, ch)));
        float centerX = item.xPercent * cw;
        float centerY = item.yPercent * ch;
        int left = Math.round(centerX - targetSize * 0.5f);
        int top = Math.round(centerY - targetSize * 0.5f);
        lp.width = targetSize;
        lp.height = targetSize;
        lp.leftMargin = Math.max(0, Math.min(Math.max(0, cw - targetSize), left));
        lp.topMargin = Math.max(0, Math.min(Math.max(0, ch - targetSize), top));
        setLayoutParams(lp);
    }

    private float currentExpandedRadius() {
        int collapsedSize = Math.round(dp(item.sizeDp));
        int targetSize = Math.round(collapsedSize * EXPANDED_SCALE);
        View parent = (View) getParent();
        if (parent != null) {
            int cw = parent.getWidth();
            int ch = parent.getHeight();
            if (cw > 0 && ch > 0) {
                targetSize = Math.max(collapsedSize, Math.min(targetSize, Math.min(cw, ch)));
            }
        } else if (getWidth() > 0 && getHeight() > 0) {
            targetSize = Math.min(getWidth(), getHeight());
        }
        return targetSize * 0.5f - dp(3f);
    }

    private void updateVector(float dx, float dy) {
        float radius = currentExpandedRadius();
        if (radius <= 0f) {
            return;
        }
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

        int next = VirtualKeyDirection.computeSector(dx, dy, radius);
        if (next != activeDirection) {
            if (next != VirtualKeyDirection.DIRECTION_NONE) {
                if (!item.holdUntilRelease) {
                    tapSlot(next);
                }
                performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY);
            }
            activeDirection = next;
        }
        invalidate();
    }

    private void releaseDirection() {
        activeDirection = VirtualKeyDirection.DIRECTION_NONE;
    }

    private void tapSlot(int direction) {
        VirtualKeySlot slot = item.getWheelSlot(direction);
        if (slot != null && !slot.isEmpty()) {
            dispatcher.setKeyComboPressed(slot.vk, slot.modifiers, true);
            dispatcher.setKeyComboPressed(slot.vk, slot.modifiers, false);
        }
    }

    private float dp(float value) {
        return value * getResources().getDisplayMetrics().density;
    }
}
