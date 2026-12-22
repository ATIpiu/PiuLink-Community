package com.limelight.piulink;

import android.app.Activity;
import android.content.SharedPreferences;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Handler;
import android.os.Looper;
import android.preference.PreferenceManager;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;

/**
 * Lightweight, non-blocking floating onboarding capsule shown once on first stream entry.
 * Guides users to the left floating menu handle, right quick dock, and gesture guide dialog.
 */
public final class StreamEntryGuideOverlay {
    private static final String PREF_SEEN = "piulink_stream_entry_guide_seen_v1";
    private static final long AUTO_DISMISS_MS = 6500L;

    private StreamEntryGuideOverlay() {}

    public static void showIfFirstTime(Activity activity, boolean trackpadMode) {
        if (activity == null || activity.isFinishing() || activity.isDestroyed()) {
            return;
        }
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(activity);
        if (prefs.getBoolean(PREF_SEEN, false)) {
            return;
        }
        View root = activity.findViewById(android.R.id.content);
        if (!(root instanceof FrameLayout)) {
            return;
        }
        FrameLayout frame = (FrameLayout) root;
        prefs.edit().putBoolean(PREF_SEEN, true).apply();

        float density = activity.getResources().getDisplayMetrics().density;
        int dp8 = Math.round(8 * density);
        int dp12 = Math.round(12 * density);
        int dp14 = Math.round(14 * density);

        LinearLayout pill = new LinearLayout(activity);
        pill.setOrientation(LinearLayout.HORIZONTAL);
        pill.setGravity(Gravity.CENTER_VERTICAL);
        pill.setPadding(dp14, dp8, dp8, dp8);

        GradientDrawable bg = new GradientDrawable();
        bg.setColor(Color.parseColor("#E616222B"));
        bg.setCornerRadius(Math.round(18 * density));
        bg.setStroke(Math.round(1 * density), Color.parseColor("#558EC5D0"));
        pill.setBackground(bg);
        pill.setElevation(Math.round(8 * density));

        TextView msg = new TextView(activity);
        msg.setText("点左侧悬浮球打开菜单/退出 · 右侧快捷栏呼出键盘");
        msg.setTextColor(Color.parseColor("#F1F5F9"));
        msg.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        msg.setPadding(0, 0, dp12, 0);
        pill.addView(msg);

        Handler handler = new Handler(Looper.getMainLooper());
        Runnable dismiss = () -> {
            if (pill.getParent() instanceof ViewGroup) {
                ((ViewGroup) pill.getParent()).removeView(pill);
            }
        };

        TextView gestureBtn = makePillButton(activity, "手势说明", "#8EC5D0", "#0F1C22", density);
        gestureBtn.setOnClickListener(v -> {
            handler.removeCallbacks(dismiss);
            dismiss.run();
            StreamGesturesGuideDialog.show(activity, trackpadMode);
        });
        LinearLayout.LayoutParams gLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        gLp.setMarginEnd(Math.round(6 * density));
        pill.addView(gestureBtn, gLp);

        TextView okBtn = makePillButton(activity, "知道了", "#263642", "#F1F5F9", density);
        okBtn.setOnClickListener(v -> {
            handler.removeCallbacks(dismiss);
            dismiss.run();
        });
        pill.addView(okBtn);

        FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.WRAP_CONTENT, FrameLayout.LayoutParams.WRAP_CONTENT);
        lp.gravity = Gravity.TOP | Gravity.CENTER_HORIZONTAL;
        lp.topMargin = Math.round(14 * density);
        lp.leftMargin = dp12;
        lp.rightMargin = dp12;
        frame.addView(pill, lp);

        handler.postDelayed(dismiss, AUTO_DISMISS_MS);
    }

    private static TextView makePillButton(Activity activity, String label, String bgHex,
                                           String fgHex, float density) {
        TextView btn = new TextView(activity);
        btn.setText(label);
        btn.setTextColor(Color.parseColor(fgHex));
        btn.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
        btn.setTypeface(null, Typeface.BOLD);
        btn.setPadding(Math.round(10 * density), Math.round(5 * density),
                Math.round(10 * density), Math.round(5 * density));
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(Color.parseColor(bgHex));
        bg.setCornerRadius(Math.round(12 * density));
        btn.setBackground(bg);
        return btn;
    }
}
