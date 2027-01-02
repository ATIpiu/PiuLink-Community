package com.limelight;

import android.content.Context;
import android.content.SharedPreferences;
import android.preference.PreferenceManager;
import androidx.test.core.app.ActivityScenario;
import androidx.test.platform.app.InstrumentationRegistry;
import com.limelight.preferences.StreamSettings;
import com.limelight.utils.UiHelper;
import org.junit.Test;
import static org.junit.Assert.*;

public final class DisplaySettingsDeviceTest {
    @Test public void openingBasicPreservesFpsAndManualBitrateAndTvHasDisplayControls() throws Exception {
        Context context = InstrumentationRegistry.getInstrumentation().getTargetContext();
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        String fps = prefs.getString("list_fps", null);
        int rate = prefs.getInt("seekbar_bitrate_kbps", -1);
        prefs.edit().putString("list_fps", "90").putInt("seekbar_bitrate_kbps", 31750).commit();
        try (ActivityScenario<StreamSettings> scenario = ActivityScenario.launch(StreamSettings.class)) {
            scenario.onActivity(activity -> {
                try {
                    java.lang.reflect.Method method = StreamSettings.class.getDeclaredMethod("selectSection", int.class);
                    method.setAccessible(true);
                    method.invoke(activity, 0);
                    StreamSettings.SettingsFragment fragment = (StreamSettings.SettingsFragment)
                            activity.getFragmentManager().findFragmentById(R.id.stream_settings);
                    assertNotNull(fragment);
                    if (!UiHelper.isTouchscreenClient(activity)) {
                        for (String key : new String[]{"checkbox_smart_display", "list_fps", "list_resolution"}) {
                            assertNotNull(key, fragment.findPreference(key));
                        }
                    }
                } catch (ReflectiveOperationException ex) { throw new AssertionError(ex); }
            });
            assertEquals("90", prefs.getString("list_fps", ""));
            assertEquals(31750, prefs.getInt("seekbar_bitrate_kbps", 0));
        } finally {
            SharedPreferences.Editor restore = prefs.edit().putString("list_fps", fps);
            if (rate < 0) restore.remove("seekbar_bitrate_kbps");
            else restore.putInt("seekbar_bitrate_kbps", rate);
            restore.commit();
        }
    }

    @Test public void focusedChoiceOverridesCheckedAppearance() {
        Context ctx = InstrumentationRegistry.getInstrumentation().getTargetContext();
        android.graphics.drawable.Drawable d = ctx.getDrawable(R.drawable.bg_sheet_choice_pill);
        d.setState(new int[]{android.R.attr.state_checked});
        android.graphics.drawable.Drawable checked = d.getCurrent();
        d.setState(new int[]{android.R.attr.state_checked, android.R.attr.state_focused});
        assertNotSame(checked, d.getCurrent());
    }
}
