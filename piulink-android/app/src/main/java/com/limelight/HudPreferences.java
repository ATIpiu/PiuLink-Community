package com.limelight;

import android.content.SharedPreferences;

import java.util.Locale;

/**
 * Single source of truth for the performance HUD preference.
 *
 * The tri-state {@code hud_mode} string is authoritative, while
 * {@code checkbox_enable_perf_overlay} is kept as a synchronized boolean mirror for
 * legacy settings pages and native telemetry collection.
 */
public final class HudPreferences {
    public static final String KEY_ENABLE_PERF_OVERLAY = "checkbox_enable_perf_overlay";
    public static final String KEY_HUD_MODE = "hud_mode";

    public static final int MODE_OFF = 0;
    public static final int MODE_SIMPLE = 1;
    public static final int MODE_DETAILED = 2;

    private HudPreferences() {
    }

    public static String modeKey(int mode) {
        if (mode == MODE_DETAILED) return "detailed";
        if (mode == MODE_SIMPLE) return "simple";
        return "off";
    }

    public static int parseMode(String value) {
        if (value != null) {
            switch (value.trim().toLowerCase(Locale.ROOT)) {
                case "detailed":
                    return MODE_DETAILED;
                case "simple":
                    return MODE_SIMPLE;
                case "off":
                    return MODE_OFF;
                default:
                    break;
            }
        }
        return -1;
    }

    public static int getMode(SharedPreferences prefs) {
        int stored = parseMode(prefs.getString(KEY_HUD_MODE, null));
        if (stored >= 0) {
            return stored;
        }
        return prefs.getBoolean(KEY_ENABLE_PERF_OVERLAY, false) ? MODE_SIMPLE : MODE_OFF;
    }

    public static boolean isEnabled(SharedPreferences prefs) {
        return getMode(prefs) != MODE_OFF;
    }

    public static void setMode(SharedPreferences prefs, int mode) {
        int clamped = Math.max(MODE_OFF, Math.min(MODE_DETAILED, mode));
        prefs.edit()
                .putBoolean(KEY_ENABLE_PERF_OVERLAY, clamped != MODE_OFF)
                .putString(KEY_HUD_MODE, modeKey(clamped))
                .apply();
    }

    public static void setEnabled(SharedPreferences prefs, boolean enabled) {
        int current = getMode(prefs);
        int next;
        if (!enabled) {
            next = MODE_OFF;
        } else if (current == MODE_DETAILED) {
            next = MODE_DETAILED;
        } else {
            next = MODE_SIMPLE;
        }
        setMode(prefs, next);
    }

    /** Mirrors a legacy boolean-only preference into the tri-state key once. */
    public static void migrate(SharedPreferences prefs) {
        int mode = getMode(prefs);
        String stored = prefs.getString(KEY_HUD_MODE, null);
        boolean enabled = prefs.getBoolean(KEY_ENABLE_PERF_OVERLAY, false);
        if (stored == null || !modeKey(mode).equals(stored) || enabled != (mode != MODE_OFF)) {
            setMode(prefs, mode);
        }
    }
}