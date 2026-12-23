package com.limelight.preferences;

import android.content.Context;
import android.content.SharedPreferences;

import java.util.ArrayList;
import java.util.Locale;

/**
 * Per-host stream preference overrides so in-stream adjustments on one host
 * never pollute global defaults or other paired hosts.
 */
public final class HostStreamPreferences {
    private static final String PREFS_NAME = "piulink_host_stream_prefs";

    private HostStreamPreferences() {}

    private static String normalizeHost(String hostUuid) {
        if (hostUuid == null) return null;
        String trimmed = hostUuid.trim();
        return trimmed.isEmpty() ? null : trimmed.toLowerCase(Locale.ROOT);
    }

    private static String scopedKey(String hostUuid, String key) {
        String normalized = normalizeHost(hostUuid);
        if (normalized == null || key == null || key.isEmpty()) return null;
        return normalized + ":" + key;
    }

    private static SharedPreferences prefs(Context context) {
        return context.getApplicationContext().getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
    }

    public static boolean has(Context context, String hostUuid, String key) {
        if (context == null) return false;
        String fullKey = scopedKey(hostUuid, key);
        return fullKey != null && prefs(context).contains(fullKey);
    }

    public static boolean getBoolean(Context context, String hostUuid, String key, boolean fallback) {
        if (context == null) return fallback;
        String fullKey = scopedKey(hostUuid, key);
        if (fullKey == null) return fallback;
        SharedPreferences p = prefs(context);
        return p.contains(fullKey) ? p.getBoolean(fullKey, fallback) : fallback;
    }

    public static void putBoolean(Context context, String hostUuid, String key, boolean value) {
        if (context == null) return;
        String fullKey = scopedKey(hostUuid, key);
        if (fullKey == null) return;
        prefs(context).edit().putBoolean(fullKey, value).apply();
    }

    public static int getInt(Context context, String hostUuid, String key, int fallback) {
        if (context == null) return fallback;
        String fullKey = scopedKey(hostUuid, key);
        if (fullKey == null) return fallback;
        SharedPreferences p = prefs(context);
        return p.contains(fullKey) ? p.getInt(fullKey, fallback) : fallback;
    }

    public static void putInt(Context context, String hostUuid, String key, int value) {
        if (context == null) return;
        String fullKey = scopedKey(hostUuid, key);
        if (fullKey == null) return;
        prefs(context).edit().putInt(fullKey, value).apply();
    }

    public static String getString(Context context, String hostUuid, String key, String fallback) {
        if (context == null) return fallback;
        String fullKey = scopedKey(hostUuid, key);
        if (fullKey == null) return fallback;
        SharedPreferences p = prefs(context);
        return p.contains(fullKey) ? p.getString(fullKey, fallback) : fallback;
    }

    public static void putString(Context context, String hostUuid, String key, String value) {
        if (context == null) return;
        String fullKey = scopedKey(hostUuid, key);
        if (fullKey == null) return;
        prefs(context).edit().putString(fullKey, value).apply();
    }

    public static void clearHost(Context context, String hostUuid) {
        if (context == null) return;
        String normalized = normalizeHost(hostUuid);
        if (normalized == null) return;
        String prefix = normalized + ":";
        SharedPreferences p = prefs(context);
        SharedPreferences.Editor editor = p.edit();
        boolean changed = false;
        for (String existing : new ArrayList<>(p.getAll().keySet())) {
            if (existing.startsWith(prefix)) {
                editor.remove(existing);
                changed = true;
            }
        }
        if (changed) {
            editor.apply();
        }
    }
}
