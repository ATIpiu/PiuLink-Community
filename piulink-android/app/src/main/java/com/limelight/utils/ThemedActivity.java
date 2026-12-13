package com.limelight.utils;

import android.app.Activity;
import android.content.Context;
import android.content.res.Configuration;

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
            }
        } else {
            int displayed = getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK;
            if (displayed != preferred) {
                recreate();
            }
        }
    }
}
