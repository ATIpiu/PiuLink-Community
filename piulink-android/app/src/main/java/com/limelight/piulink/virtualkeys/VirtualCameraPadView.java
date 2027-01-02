package com.limelight.piulink.virtualkeys;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.DashPathEffect;
import android.graphics.Paint;
import android.graphics.RectF;
import android.graphics.Typeface;
import android.view.MotionEvent;
import android.view.View;

import com.limelight.nvstream.input.MouseButtonPacket;

import java.util.Locale;

/**
 * UU-style 3D game camera look pad (default right-half screen swipe zone).
 * Placed below all virtual buttons in z-order so buttons on the right half still receive taps,
 * while swiping any open space smoothly rotates the 3D camera with independent multi-touch tracking.
 */
public final class VirtualCameraPadView extends View {
    public interface EditListener {
        void onSelected(VirtualKeyItem item);
        void onDragged(VirtualKeyItem item, float newXPercent, float newYPercent);
        void onResizedArea(VirtualKeyItem item, float newWidthPercent, float newHeightPercent);
        void onEditGestureFinished(VirtualKeyItem item);
    }

    private final VirtualKeyItem item;
    private final VirtualKeyInputDispatcher dispatcher;
    private final VirtualCameraLookGesture lookGesture = new VirtualCameraLookGesture();

    private boolean editMode;
    private boolean selected;
    private EditListener editListener;

    private int activePointerId = MotionEvent.INVALID_POINTER_ID;
    private byte heldMouseButton = 0;
    private float touchVisualX;
    private float touchVisualY;
    private boolean touchVisualActive;

    private int dragPointerId = MotionEvent.INVALID_POINTER_ID;
    private boolean resizingInEdit;
    private float dragStartRawX;
    private float dragStartRawY;
    private float dragStartXPercent;
    private float dragStartYPercent;
    private float resizeStartWidthPercent;
    private float resizeStartHeightPercent;

    private final Paint fillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint editBorderPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint bracketPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint reticlePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint reticleRingPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint titlePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint subtitlePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint handleFillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint handleStrokePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final RectF bounds = new RectF();

    public VirtualCameraPadView(Context context, VirtualKeyItem item, VirtualKeyInputDispatcher dispatcher) {
        super(context);
        this.item = item;
        this.dispatcher = dispatcher;
        setFocusable(false);
        setClickable(false);

        fillPaint.setStyle(Paint.Style.FILL);

        editBorderPaint.setStyle(Paint.Style.STROKE);
        editBorderPaint.setStrokeWidth(dp(2f));
        editBorderPaint.setPathEffect(new DashPathEffect(new float[]{dp(6), dp(4)}, 0));

        bracketPaint.setStyle(Paint.Style.STROKE);
        bracketPaint.setStrokeWidth(dp(1.5f));
        bracketPaint.setStrokeCap(Paint.Cap.ROUND);

        reticlePaint.setStyle(Paint.Style.FILL);
        reticlePaint.setColor(0x4438BDF8);

        reticleRingPaint.setStyle(Paint.Style.STROKE);
        reticleRingPaint.setStrokeWidth(dp(1.5f));
        reticleRingPaint.setColor(0x9938BDF8);

        titlePaint.setTextAlign(Paint.Align.CENTER);
        titlePaint.setTypeface(Typeface.create(Typeface.SANS_SERIF, Typeface.BOLD));
        titlePaint.setColor(0xFFEAF6FF);
        titlePaint.setTextSize(dp(15f));

        subtitlePaint.setTextAlign(Paint.Align.CENTER);
        subtitlePaint.setTypeface(Typeface.create(Typeface.SANS_SERIF, Typeface.NORMAL));
        subtitlePaint.setColor(0xCCE2E8F0);
        subtitlePaint.setTextSize(dp(12f));

        handleFillPaint.setStyle(Paint.Style.FILL);
        handleFillPaint.setColor(0xFFF4C77B);

        handleStrokePaint.setStyle(Paint.Style.STROKE);
        handleStrokePaint.setStrokeWidth(dp(1.6f));
        handleStrokePaint.setColor(0xFF0F172A);
        handleStrokePaint.setStrokeCap(Paint.Cap.ROUND);
    }

    public VirtualKeyItem getItem() {
        return item;
    }

    public void setEditMode(boolean editMode) {
        if (this.editMode != editMode) {
            this.editMode = editMode;
            releaseActiveInput();
            dragPointerId = MotionEvent.INVALID_POINTER_ID;
            resizingInEdit = false;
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
        if (heldMouseButton != 0) {
            dispatcher.setMouseButtonPressed(heldMouseButton, false);
            heldMouseButton = 0;
        }
        activePointerId = MotionEvent.INVALID_POINTER_ID;
        lookGesture.reset();
        if (touchVisualActive) {
            touchVisualActive = false;
            invalidate();
        }
    }

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        if (editMode) {
            return handleEditTouch(event);
        }
        return handlePlayTouch(event);
    }

    private boolean handlePlayTouch(MotionEvent event) {
        int action = event.getActionMasked();
        switch (action) {
            case MotionEvent.ACTION_DOWN:
            case MotionEvent.ACTION_POINTER_DOWN: {
                if (activePointerId != MotionEvent.INVALID_POINTER_ID) {
                    return true;
                }
                int idx = event.getActionIndex();
                activePointerId = event.getPointerId(idx);
                float x = event.getX(idx);
                float y = event.getY(idx);
                lookGesture.start(x, y);
                touchVisualX = x;
                touchVisualY = y;
                touchVisualActive = true;
                if (item.cameraHoldButton != 0) {
                    heldMouseButton = item.cameraHoldButton;
                    dispatcher.setMouseButtonPressed(heldMouseButton, true);
                }
                invalidate();
                return true;
            }
            case MotionEvent.ACTION_MOVE: {
                if (activePointerId == MotionEvent.INVALID_POINTER_ID) {
                    return false;
                }
                int idx = event.findPointerIndex(activePointerId);
                if (idx < 0) {
                    releaseActiveInput();
                    return true;
                }
                float x = event.getX(idx);
                float y = event.getY(idx);
                touchVisualX = x;
                touchVisualY = y;
                if (lookGesture.update(x, y, item.cameraSensitivity, item.cameraInvertX, item.cameraInvertY)) {
                    dispatcher.sendCameraMove(lookGesture.getDeltaX(), lookGesture.getDeltaY());
                }
                invalidate();
                return true;
            }
            case MotionEvent.ACTION_POINTER_UP: {
                int idx = event.getActionIndex();
                if (event.getPointerId(idx) == activePointerId) {
                    releaseActiveInput();
                }
                return true;
            }
            case MotionEvent.ACTION_UP:
            case MotionEvent.ACTION_CANCEL:
                releaseActiveInput();
                return true;
            default:
                return false;
        }
    }

    private boolean handleEditTouch(MotionEvent event) {
        int action = event.getActionMasked();
        switch (action) {
            case MotionEvent.ACTION_DOWN: {
                dragPointerId = event.getPointerId(0);
                dragStartRawX = event.getRawX();
                dragStartRawY = event.getRawY();
                dragStartXPercent = item.xPercent;
                dragStartYPercent = item.yPercent;
                resizeStartWidthPercent = item.widthPercent;
                resizeStartHeightPercent = item.heightPercent;
                float handleZone = dp(44f);
                resizingInEdit = selected
                        && event.getX() >= getWidth() - handleZone
                        && event.getY() >= getHeight() - handleZone;
                if (editListener != null) {
                    editListener.onSelected(item);
                }
                return true;
            }
            case MotionEvent.ACTION_MOVE: {
                if (dragPointerId == MotionEvent.INVALID_POINTER_ID) return false;
                int idx = event.findPointerIndex(dragPointerId);
                if (idx < 0) return false;
                View parent = (View) getParent();
                int pw = parent != null ? parent.getWidth() : 0;
                int ph = parent != null ? parent.getHeight() : 0;
                if (pw <= 0 || ph <= 0) return true;
                float dx = event.getRawX() + event.getX(idx) - event.getX() - dragStartRawX;
                float dy = event.getRawY() + event.getY(idx) - event.getY() - dragStartRawY;
                if (resizingInEdit) {
                    float nextW = VirtualKeyItem.clamp(
                            resizeStartWidthPercent + (dx / pw),
                            VirtualKeyItem.MIN_AREA_PERCENT,
                            VirtualKeyItem.MAX_AREA_PERCENT);
                    float nextH = VirtualKeyItem.clamp(
                            resizeStartHeightPercent + (dy / ph),
                            VirtualKeyItem.MIN_AREA_PERCENT,
                            VirtualKeyItem.MAX_AREA_PERCENT);
                    if (editListener != null) {
                        editListener.onResizedArea(item, nextW, nextH);
                    }
                } else {
                    float nextX = dragStartXPercent + (dx / pw);
                    float nextY = dragStartYPercent + (dy / ph);
                    if (editListener != null) {
                        editListener.onDragged(item, nextX, nextY);
                    }
                }
                return true;
            }
            case MotionEvent.ACTION_POINTER_UP:
                if (event.getPointerId(event.getActionIndex()) != dragPointerId) return true;
                // The edit gesture belongs to this pointer only.
            case MotionEvent.ACTION_UP:
            case MotionEvent.ACTION_CANCEL:
                if (dragPointerId != MotionEvent.INVALID_POINTER_ID) {
                    dragPointerId = MotionEvent.INVALID_POINTER_ID;
                    resizingInEdit = false;
                    if (editListener != null) {
                        editListener.onEditGestureFinished(item);
                    }
                }
                return true;
            default:
                return false;
        }
    }

    @Override
    protected void onDraw(Canvas canvas) {
        super.onDraw(canvas);
        float w = getWidth();
        float h = getHeight();
        if (w <= 0 || h <= 0) return;

        float inset = dp(3f);
        float radius = dp(14f);
        bounds.set(inset, inset, w - inset, h - inset);

        if (editMode) {
            fillPaint.setColor(selected ? 0x3338BDF8 : 0x1AFFFFFF);
            canvas.drawRoundRect(bounds, radius, radius, fillPaint);

            editBorderPaint.setColor(selected ? 0xFF38BDF8 : 0x99FFFFFF);
            canvas.drawRoundRect(bounds, radius, radius, editBorderPaint);

            String title = (item.label != null && !item.label.trim().isEmpty()) ? item.label : "视角区";
            String subtitle = formatCameraSubtitle(item);
            float cx = w * 0.5f;
            float cy = h * 0.5f;
            canvas.drawText(title, cx, cy - dp(4f), titlePaint);
            canvas.drawText(subtitle, cx, cy + dp(16f), subtitlePaint);

            if (selected) {
                float handleR = dp(12f);
                float hx = w - inset - handleR;
                float hy = h - inset - handleR;
                canvas.drawCircle(hx, hy, handleR, handleFillPaint);
                float d = dp(4f);
                canvas.drawLine(hx - d, hy + d, hx + d, hy - d, handleStrokePaint);
                canvas.drawLine(hx, hy + d, hx + d, hy, handleStrokePaint);
            }
            return;
        }

        // Play mode: ultra-subtle corner brackets so the 3D scene stays completely unobstructed,
        // plus a crisp subtle touch reticle while swiping.
        bracketPaint.setColor(touchVisualActive ? 0x6638BDF8 : 0x2EFFFFFF);
        float len = Math.min(dp(14f), Math.min(w, h) * 0.16f);
        // Top-left
        canvas.drawLine(bounds.left, bounds.top + len, bounds.left, bounds.top, bracketPaint);
        canvas.drawLine(bounds.left, bounds.top, bounds.left + len, bounds.top, bracketPaint);
        // Top-right
        canvas.drawLine(bounds.right - len, bounds.top, bounds.right, bounds.top, bracketPaint);
        canvas.drawLine(bounds.right, bounds.top, bounds.right, bounds.top + len, bracketPaint);
        // Bottom-left
        canvas.drawLine(bounds.left, bounds.bottom - len, bounds.left, bounds.bottom, bracketPaint);
        canvas.drawLine(bounds.left, bounds.bottom, bounds.left + len, bounds.bottom, bracketPaint);
        // Bottom-right
        canvas.drawLine(bounds.right - len, bounds.bottom, bounds.right, bounds.bottom, bracketPaint);
        canvas.drawLine(bounds.right, bounds.bottom, bounds.right, bounds.bottom - len, bracketPaint);

        if (touchVisualActive) {
            canvas.drawCircle(touchVisualX, touchVisualY, dp(18f), reticlePaint);
            canvas.drawCircle(touchVisualX, touchVisualY, dp(18f), reticleRingPaint);
        }
    }

    static String formatCameraSubtitle(VirtualKeyItem item) {
        String mode;
        if (item.cameraHoldButton == MouseButtonPacket.BUTTON_RIGHT) {
            mode = "右键旋转";
        } else if (item.cameraHoldButton == MouseButtonPacket.BUTTON_LEFT) {
            mode = "左键旋转";
        } else {
            mode = "自由视角";
        }
        StringBuilder sb = new StringBuilder();
        sb.append(mode).append(" · ").append(String.format(Locale.US, "%.1fx", item.cameraSensitivity));
        if (item.cameraInvertX) sb.append(" · 反转X");
        if (item.cameraInvertY) sb.append(" · 反转Y");
        return sb.toString();
    }

    private float dp(float value) {
        return value * getResources().getDisplayMetrics().density;
    }
}
