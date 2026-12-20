package com.limelight.utils;

import android.app.Activity;
import android.content.Context;
import android.content.res.Configuration;
import android.os.Build;
import android.view.View;
import android.view.Window;
import android.view.WindowInsetsController;

public abstract class ThemedActivity extends Activity {
    private int appliedNightPreference = Configuration.UI_MODE_NIGHT_UNDEFINED;

    @Override
    protected void attachBaseContext(Context base) {
        super.attachBaseContext(base);
        appliedNightPreference = UiHelper.preferredNightMode(base);
        Configuration override = UiHelper.themeOverride(base);
        if (override != null) {
            applyOverrideConfiguration(override);
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        int preferred = UiHelper.preferredNightMode(this);
        if (preferred == Configuration.UI_MODE_NIGHT_UNDEFINED) {
            if (appliedNightPreference != Configuration.UI_MODE_NIGHT_UNDEFINED) {
                recreate();
                return;
            }
        } else {
            int displayed = getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK;
            if (displayed != preferred) {
                recreate();
                return;
            }
        }
        syncSystemBarIconContrast();
    }

    private void syncSystemBarIconContrast() {
        Window window = getWindow();
        if (window == null) {
            return;
        }
        boolean isDark = (getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK)
                == Configuration.UI_MODE_NIGHT_YES;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            WindowInsetsController controller = window.getInsetsController();
            if (controller != null) {
                int mask = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS
                        | WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
                controller.setSystemBarsAppearance(isDark ? 0 : mask, mask);
            }
        } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            View decor = window.getDecorView();
            int flags = decor.getSystemUiVisibility();
            if (isDark) {
                flags &= ~View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR;
            } else {
                flags |= View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR;
            }
            decor.setSystemUiVisibility(flags);
        }
    }
}
