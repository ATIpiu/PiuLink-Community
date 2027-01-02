package com.limelight.piulink;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.RectF;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.limelight.utils.FluidMotion;

/**
 * Creative 3-card visual mini-preview HUD selector (Off / Simple / Detailed+REC)
 * with custom-drawn mini-screen previews, red REC indicator, and "?" help popover.
 */
public final class StreamHudSegmentedPicker {
    public interface OnModeSelectedListener {
        void onModeSelected(int hudMode);
    }

    private final LinearLayout[] cards = new LinearLayout[3];
    private final TextView[] titleViews = new TextView[3];
    private final TextView statusPill;
    private final float density;

    public StreamHudSegmentedPicker(Context context, LinearLayout parentCard, int initialMode,
                                    OnModeSelectedListener listener) {
        this.density = context.getResources().getDisplayMetrics().density;

        LinearLayout container = new LinearLayout(context);
        container.setOrientation(LinearLayout.VERTICAL);
        container.setPadding(dp(12), dp(10), dp(12), dp(12));

        // Header row: "性能浮层 (HUD)" + "?" badge + right status pill
        LinearLayout headerRow = new LinearLayout(context);
        headerRow.setOrientation(LinearLayout.HORIZONTAL);
        headerRow.setGravity(Gravity.CENTER_VERTICAL);
        headerRow.setPadding(dp(2), 0, dp(2), dp(8));

        TextView title = new TextView(context);
        title.setText("性能浮层 (HUD)");
        title.setTextColor(Color.parseColor("#9AB3B7"));
        title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
        title.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        headerRow.addView(title, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        TextView helpBadge = StreamHelpPopover.createBadge(context, StreamHelpPopover.HUD);
        LinearLayout.LayoutParams helpLp = new LinearLayout.LayoutParams(dp(19), dp(19));
        helpLp.setMarginStart(dp(6));
        headerRow.addView(helpBadge, helpLp);

        View spacer = new View(context);
        headerRow.addView(spacer, new LinearLayout.LayoutParams(0, 1, 1f));

        statusPill = new TextView(context);
        statusPill.setTextColor(Color.parseColor("#8EC5D0"));
        statusPill.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
        statusPill.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        headerRow.addView(statusPill, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        container.addView(headerRow, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        // 3-card grid row
        LinearLayout cardRow = new LinearLayout(context);
        cardRow.setOrientation(LinearLayout.HORIZONTAL);

        String[] labels = {"关闭", "简洁", "详细·REC"};
        String[] subs = {"纯净画面", "FPS·延迟", "全链路日志"};
        int gap = dp(7);
        for (int i = 0; i < 3; i++) {
            final int mode = i;
            LinearLayout card = new LinearLayout(context);
            card.setOrientation(LinearLayout.VERTICAL);
            card.setGravity(Gravity.CENTER_HORIZONTAL);
            card.setPadding(dp(7), dp(8), dp(7), dp(8));
            card.setClickable(true);
            card.setFocusable(true);
            card.setFocusableInTouchMode(false);
            FluidMotion.installPressSpring(card, 0.96f);

            MiniHudPreviewView preview = new MiniHudPreviewView(context, mode);
            LinearLayout.LayoutParams prevLp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT, dp(32));
            prevLp.bottomMargin = dp(6);
            card.addView(preview, prevLp);

            TextView labelView = new TextView(context);
            labelView.setText(labels[i]);
            labelView.setGravity(Gravity.CENTER);
            labelView.setSingleLine(true);
            labelView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
            labelView.setTypeface(Typeface.create("sans-serif-medium", Typeface.BOLD));
            card.addView(labelView, new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

            TextView subView = new TextView(context);
            subView.setText(subs[i]);
            subView.setGravity(Gravity.CENTER);
            subView.setSingleLine(true);
            subView.setTextColor(Color.parseColor("#8EA7AB"));
            subView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.5f);
            LinearLayout.LayoutParams subLp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
            subLp.topMargin = dp(1);
            card.addView(subView, subLp);

            card.setOnClickListener(v -> {
                syncSelection(mode);
                if (listener != null) {
                    listener.onModeSelected(mode);
                }
            });

            LinearLayout.LayoutParams cardLp = new LinearLayout.LayoutParams(
                    0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
            if (i < 2) cardLp.setMarginEnd(gap);
            cardRow.addView(card, cardLp);

            cards[i] = card;
            titleViews[i] = labelView;
        }
        container.addView(cardRow, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        TextView hint = new TextView(context);
        hint.setText("关闭：远端画面零遮挡（排查卡顿时可切到「详细」）");
        hint.setTextColor(Color.parseColor("#8EA7AB"));
        hint.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f);
        LinearLayout.LayoutParams hintLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        hintLp.topMargin = dp(7);
        container.addView(hint, hintLp);

        parentCard.addView(container, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        syncSelection(initialMode);
    }

    public void syncSelection(int hudMode) {
        int clamped = Math.max(0, Math.min(2, hudMode));
        for (int i = 0; i < 3; i++) {
            boolean active = (i == clamped);
            LinearLayout card = cards[i];
            TextView label = titleViews[i];
            GradientDrawable bg = new GradientDrawable();
            bg.setCornerRadius(dp(12));
            if (active) {
                bg.setColor(0x268EC5D0);
                bg.setStroke(Math.max(1, Math.round(1.5f * density)), Color.parseColor("#8EC5D0"));
                label.setTextColor(Color.parseColor("#AEE3EC"));
            } else {
                bg.setColor(0x08FFFFFF);
                bg.setStroke(Math.max(1, dp(1)), 0x1AFFFFFF);
                label.setTextColor(Color.parseColor("#EDF5F3"));
            }
            GradientDrawable focused = new GradientDrawable();
            focused.setCornerRadius(dp(12));
            focused.setColor(0x4057A8C0);
            focused.setStroke(Math.max(2, dp(3)), 0xFFAEE3EC);
            android.graphics.drawable.StateListDrawable states = new android.graphics.drawable.StateListDrawable();
            states.addState(new int[]{android.R.attr.state_focused}, focused);
            states.addState(new int[]{}, bg);
            card.setBackground(states);
            card.setSelected(active);
        }
        if (clamped == 1) {
            statusPill.setText("简洁模式");
        } else if (clamped == 2) {
            statusPill.setText("详细 · 自动日志");
        } else {
            statusPill.setText("已关闭");
        }
    }

    private int dp(int value) {
        return Math.round(value * density);
    }

    /** Crisp custom-drawn mini-screen preview for Off / Simple / Detailed+REC HUD modes. */
    private static final class MiniHudPreviewView extends View {
        private final int mode;
        private final float d;
        private final Paint fillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint strokePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final RectF rect = new RectF();

        MiniHudPreviewView(Context context, int mode) {
            super(context);
            this.mode = mode;
            this.d = context.getResources().getDisplayMetrics().density;
            strokePaint.setStyle(Paint.Style.STROKE);
            strokePaint.setStrokeWidth(Math.max(1f, d));
        }

        @Override
        protected void onDraw(Canvas canvas) {
            super.onDraw(canvas);
            float w = getWidth();
            float h = getHeight();
            if (w <= 0 || h <= 0) return;

            float radius = 6f * d;
            float inset = 0.5f * d;
            rect.set(inset, inset, w - inset, h - inset);

            // Mini dark screen background
            fillPaint.setColor(Color.parseColor("#091216"));
            canvas.drawRoundRect(rect, radius, radius, fillPaint);

            strokePaint.setColor(0x1CFFFFFF);
            canvas.drawRoundRect(rect, radius, radius, strokePaint);

            if (mode == 0) {
                // Off: quiet centered dash
                fillPaint.setColor(0x40FFFFFF);
                float barW = Math.min(w * 0.34f, 22f * d);
                float barH = 2.2f * d;
                rect.set((w - barW) / 2f, (h - barH) / 2f, (w + barW) / 2f, (h + barH) / 2f);
                canvas.drawRoundRect(rect, barH, barH, fillPaint);
            } else if (mode == 1) {
                // Simple: 1 crisp Glacier pill at top-left
                fillPaint.setColor(Color.parseColor("#8EC5D0"));
                float pad = 5.5f * d;
                float barW = Math.min(w * 0.58f, 36f * d);
                float barH = 4.2f * d;
                rect.set(pad, pad, pad + barW, pad + barH);
                canvas.drawRoundRect(rect, barH, barH, fillPaint);
            } else {
                // Detailed + REC: emerald top bar, 2 Glacier telemetry lines, red REC dot at top-right
                float pad = 4.5f * d;
                fillPaint.setColor(Color.parseColor("#4ADE80"));
                rect.set(pad, pad, pad + Math.min(w * 0.46f, 28f * d), pad + 3.2f * d);
                canvas.drawRoundRect(rect, 2f * d, 2f * d, fillPaint);

                fillPaint.setColor(Color.parseColor("#8EC5D0"));
                float y2 = pad + 6.5f * d;
                rect.set(pad, y2, pad + Math.min(w * 0.40f, 24f * d), y2 + 2.2f * d);
                canvas.drawRoundRect(rect, 1.5f * d, 1.5f * d, fillPaint);

                float y3 = y2 + 4.5f * d;
                rect.set(pad, y3, pad + Math.min(w * 0.32f, 20f * d), y3 + 2.2f * d);
                canvas.drawRoundRect(rect, 1.5f * d, 1.5f * d, fillPaint);

                // Red REC dot at top-right
                fillPaint.setColor(Color.parseColor("#F87171"));
                float r = 2.6f * d;
                canvas.drawCircle(w - pad - r, pad + r, r, fillPaint);
            }
        }
    }
}
