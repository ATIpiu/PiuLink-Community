package com.limelight.piulink;

import android.content.Context;
import android.content.SharedPreferences;

import com.limelight.nvstream.http.ComputerDetails;

public final class DeviceRemarks {
    private static final String PREFS = "piulink_device_remarks";
    public static final int MAX_LENGTH = 40;

    private DeviceRemarks() {}

    public static String get(Context context, String uuid) {
        if (context == null || uuid == null || uuid.isEmpty()) return "";
        SharedPreferences prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        String key = uuid.toLowerCase(java.util.Locale.ROOT);
        if (prefs.contains(key)) return prefs.getString(key, "");
        for (String legacy : prefs.getAll().keySet()) {
            if (legacy.equalsIgnoreCase(uuid)) return prefs.getString(legacy, "");
        }
        return "";
    }

    public static void set(Context context, String uuid, String remark) {
        if (context == null || uuid == null || uuid.isEmpty()) return;
        SharedPreferences prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        String cleaned = sanitize(remark);
        String key = uuid.toLowerCase(java.util.Locale.ROOT);
        SharedPreferences.Editor edit = prefs.edit();
        for (String legacy : prefs.getAll().keySet()) {
            if (legacy.equalsIgnoreCase(uuid)) edit.remove(legacy);
        }
        if (!cleaned.isEmpty()) edit.putString(key, cleaned);
        edit.apply();
    }

    public static void remove(Context context, String uuid) {
        set(context, uuid, "");
    }

    public static String displayName(Context context, ComputerDetails details) {
        if (details == null) return "";
        return DeviceRemarkPolicy.resolveDisplayName(get(context, details.uuid), details.name);
    }

    public static String displayNameWithRaw(Context context, ComputerDetails details) {
        if (details == null) return "";
        String raw = details.name != null ? details.name.trim() : "";
        String remark = sanitize(get(context, details.uuid));
        if (remark.isEmpty() || remark.equals(raw)) {
            return raw;
        }
        return raw.isEmpty() ? remark : (remark + " (" + raw + ")");
    }

    public static String sanitize(String raw) {
        return DeviceRemarkPolicy.sanitize(raw);
    }
}
