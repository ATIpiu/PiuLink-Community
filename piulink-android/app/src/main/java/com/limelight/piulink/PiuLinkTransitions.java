package com.limelight.piulink;

import android.app.Activity;
import android.content.Context;
import android.content.SharedPreferences;
import android.os.Build;
import android.preference.PreferenceManager;
import android.provider.Settings;

import com.limelight.R;

/**
 * 1:1 Matte Glass Activity transition choreography matching Windows
 * (--pl-ease-spring: cubic-bezier(0.22, 1, 0.36, 1), 260ms page / 220ms modal).
 */
public final class PiuLinkTransitions {
    private static final String PREF_REDUCED_MOTION = "matte_reduced_motion";

    private PiuLinkTransitions() {}

    public static boolean isReducedMotion(Context context) {
        if (context == null) return false;
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        if (prefs.getBoolean(PREF_REDUCED_MOTION, false)) {
            return true;
        }
        try {
            float scale = Settings.Global.getFloat(
                    context.getContentResolver(),
                    Settings.Global.ANIMATOR_DURATION_SCALE,
                    1f);
            return scale == 0f;
        } catch (Throwable ignored) {
            return false;
        }
    }

    @SuppressWarnings("deprecation")
    private static void applyTransition(Activity activity, boolean isClose, int enterAnim, int exitAnim) {
        if (activity == null) return;
        final int enter = isReducedMotion(activity) ? 0 : enterAnim;
        final int exit = isReducedMotion(activity) ? 0 : exitAnim;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            activity.overrideActivityTransition(
                    isClose ? Activity.OVERRIDE_TRANSITION_CLOSE : Activity.OVERRIDE_TRANSITION_OPEN,
                    enter,
                    exit);
        } else {
            activity.overridePendingTransition(enter, exit);
        }
    }

    public static void applyForward(Activity activity) {
        applyTransition(activity, false, R.anim.pl_page_enter_forward, R.anim.pl_page_exit_forward);
    }

    public static void applyBack(Activity activity) {
        applyTransition(activity, true, R.anim.pl_page_enter_back, R.anim.pl_page_exit_back);
    }

    public static void applyModalEnter(Activity activity) {
        applyTransition(activity, false, R.anim.pl_modal_enter, R.anim.pl_page_exit_forward);
    }

    public static void applyModalExit(Activity activity) {
        applyTransition(activity, true, R.anim.pl_page_enter_back, R.anim.pl_modal_exit);
    }
}
