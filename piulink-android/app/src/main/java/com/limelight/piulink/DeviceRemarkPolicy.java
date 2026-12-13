package com.limelight.piulink;

/** Pure-Java device remark sanitization and display-name fallback policy. */
public final class DeviceRemarkPolicy {
    public static final int MAX_LENGTH = 40;

    private DeviceRemarkPolicy() {}

    public static String sanitize(String raw) {
        if (raw == null) return "";
        StringBuilder out = new StringBuilder(Math.min(raw.length(), MAX_LENGTH));
        String trimmed = raw.trim();
        for (int i = 0; i < trimmed.length() && out.length() < MAX_LENGTH; i++) {
            char c = trimmed.charAt(i);
            if (!Character.isISOControl(c)) out.append(c);
        }
        return out.toString().trim();
    }

    public static String resolveDisplayName(String remark, String fallbackName) {
        if (remark != null && !remark.isEmpty()) return remark;
        return fallbackName != null ? fallbackName : "";
    }
}
