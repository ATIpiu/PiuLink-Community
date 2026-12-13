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
        return prefs.getString(uuid, "");
    }

    public static void set(Context context, String uuid, String remark) {
        if (context == null || uuid == null || uuid.isEmpty()) return;
        SharedPreferences prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        String cleaned = sanitize(remark);
        if (cleaned.isEmpty()) {
            prefs.edit().remove(uuid).apply();
        } else {
            prefs.edit().putString(uuid, cleaned).apply();
        }
    }

    public static void remove(Context context, String uuid) {
        set(context, uuid, "");
    }

    public static String displayName(Context context, ComputerDetails details) {
        if (details == null) return "";
        return DeviceRemarkPolicy.resolveDisplayName(get(context, details.uuid), details.name);
    }

    public static String sanitize(String raw) {
        return DeviceRemarkPolicy.sanitize(raw);
    }
}
