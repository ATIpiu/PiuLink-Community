package com.limelight.piulink;

import android.content.Context;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;

/**
 * Creative 3-state HUD segmented selector (Off / Simple / Detailed+REC)
 * with live dynamic helper subtitle underneath.
 */
public final class StreamHudSegmentedPicker {
    public interface OnModeSelectedListener {
        void onModeSelected(int hudMode);
    }

    private final TextView[] tabs = new TextView[3];
    private final TextView hintView;
    private final float density;

    public StreamHudSegmentedPicker(Context context, LinearLayout parentCard, int initialMode,
                                    OnModeSelectedListener listener) {
        this.density = context.getResources().getDisplayMetrics().density;

        LinearLayout container = new LinearLayout(context);
        container.setOrientation(LinearLayout.VERTICAL);
        container.setPadding(dp(14), dp(8), dp(14), dp(12));

        TextView title = new TextView(context);
        title.setText("性能浮层 (HUD)");
        title.setTextColor(Color.parseColor("#B8CBD9"));
        title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
        title.setPadding(0, 0, 0, dp(6));
        container.addView(title);

        LinearLayout track = new LinearLayout(context);
        track.setOrientation(LinearLayout.HORIZONTAL);
        track.setPadding(dp(3), dp(3), dp(3), dp(3));
        GradientDrawable trackBg = new GradientDrawable();
        trackBg.setColor(Color.parseColor("#0E151B"));
        trackBg.setCornerRadius(dp(12));
        trackBg.setStroke(dp(1), Color.parseColor("#2E3C45"));
        track.setBackground(trackBg);

        String[] labels = {"关闭", "简洁", "详细 · REC"};
        for (int i = 0; i < 3; i++) {
            final int mode = i;
            TextView tab = new TextView(context);
            tab.setText(labels[i]);
            tab.setGravity(Gravity.CENTER);
            tab.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
            tab.setPadding(dp(6), dp(7), dp(6), dp(7));
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                    0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
            tab.setLayoutParams(lp);
            tab.setOnClickListener(v -> {
                syncSelection(mode);
                if (listener != null) {
                    listener.onModeSelected(mode);
                }
            });
            tabs[i] = tab;
            track.addView(tab);
        }
        container.addView(track, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        hintView = new TextView(context);
        hintView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
        hintView.setPadding(dp(2), dp(6), dp(2), 0);
        container.addView(hintView);

        parentCard.addView(container, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        syncSelection(initialMode);
    }

    public void syncSelection(int hudMode) {
        int clamped = Math.max(0, Math.min(2, hudMode));
        for (int i = 0; i < 3; i++) {
            boolean active = (i == clamped);
            TextView tab = tabs[i];
            if (active) {
                GradientDrawable pill = new GradientDrawable();
                pill.setColor(Color.parseColor("#8EC5D0"));
                pill.setCornerRadius(dp(9));
                tab.setBackground(pill);
                tab.setTextColor(Color.parseColor("#0F1C22"));
                tab.setTypeface(null, Typeface.BOLD);
            } else {
                tab.setBackground(null);
                tab.setTextColor(Color.parseColor("#B8CBD9"));
                tab.setTypeface(null, Typeface.NORMAL);
            }
        }
        if (clamped == 1) {
            hintView.setText("左上角显示 1 行核心帧率、延迟与码率");
            hintView.setTextColor(Color.parseColor("#B8CBD9"));
        } else if (clamped == 2) {
            hintView.setText("● 全链路耗时拆解，并自动每秒写入诊断日志");
            hintView.setTextColor(Color.parseColor("#8EC5D0"));
        } else {
            hintView.setText("隐藏性能浮层，远端画面零遮挡");
            hintView.setTextColor(Color.parseColor("#8FA3B3"));
        }
    }

    private int dp(int value) {
        return Math.round(value * density);
    }
}
