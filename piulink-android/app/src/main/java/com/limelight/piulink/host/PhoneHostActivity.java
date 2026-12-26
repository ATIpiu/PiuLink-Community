package com.limelight.piulink.host;

import android.graphics.Typeface;
import android.os.Bundle;
import android.view.Gravity;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.core.content.ContextCompat;
import androidx.core.view.WindowCompat;
import androidx.core.view.WindowInsetsControllerCompat;

import com.limelight.R;
import com.limelight.utils.ThemedActivity;
import com.limelight.utils.UiHelper;

/**
 * Standalone Activity hosting {@link PhoneHostPanel} so both touchscreen Matte Home UI
 * and direct intents / shortcuts can open the Android Phone Host control surface.
 */
public final class PhoneHostActivity extends ThemedActivity {
    private PhoneHostPanel panel;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        UiHelper.setLocale(this);

        boolean isDark = UiHelper.isDarkThemeResolved(this);
        int bgColor = ContextCompat.getColor(this, R.color.piulink_background);
        int barColor = ContextCompat.getColor(this, R.color.piulink_rail);
        getWindow().setStatusBarColor(barColor);
        getWindow().setNavigationBarColor(bgColor);
        WindowInsetsControllerCompat insetsController =
                WindowCompat.getInsetsController(getWindow(), getWindow().getDecorView());
        if (insetsController != null) {
            insetsController.setAppearanceLightStatusBars(!isDark);
            insetsController.setAppearanceLightNavigationBars(!isDark);
        }

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setBackgroundColor(bgColor);

        LinearLayout topBar = new LinearLayout(this);
        topBar.setOrientation(LinearLayout.HORIZONTAL);
        topBar.setGravity(Gravity.CENTER_VERTICAL);
        topBar.setBackgroundColor(barColor);
        int padH = dp(16);
        int padV = dp(12);
        topBar.setPadding(padH, padV, padH, padV);

        TextView backBtn = new TextView(this);
        backBtn.setText("← 返回");
        backBtn.setTextSize(15);
        backBtn.setTextColor(ContextCompat.getColor(this, R.color.piulink_blue));
        backBtn.setPadding(dp(4), dp(6), dp(14), dp(6));
        backBtn.setOnClickListener(v -> finish());
        topBar.addView(backBtn, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        TextView title = new TextView(this);
        title.setText(R.string.nav_phone_host);
        title.setTextSize(17);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        title.setTextColor(ContextCompat.getColor(this, R.color.piulink_text_primary));
        topBar.addView(title, new LinearLayout.LayoutParams(
                0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        root.addView(topBar, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        panel = new PhoneHostPanel(this);
        root.addView(panel, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f));

        root.setFitsSystemWindows(true);
        setContentView(root);
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (panel != null) {
            panel.onHostTabSelected();
            panel.refreshState();
        }
    }

    private int dp(int value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }
}
