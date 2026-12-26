package com.limelight.piulink;

import android.content.SharedPreferences;
import java.util.Locale;

/** Numeric overlay preferences shared by Settings and Game. */
public enum StreamLayout {
    BAR_WIDTH(0, 45, 100, 100, "%"),
    SINGLE_HEIGHT(0, 22, 48, 30, "dp"),
    DOUBLE_HEIGHT(0, 22, 48, 34, "dp"),
    BAR_FONT(0, 9, 20, 13, "sp"),
    DOUBLE_FONT(0, 9, 20, 15, "sp"),
    BAR_GAP(0, 0, 5, 1, "dp"),
    BAR_BOTTOM(0, 0, 96, 0, "dp"),
    KB_WIDTH(1, 60, 100, 100, "%"),
    KB_KEY_HEIGHT(1, 18, 40, 30, "dp"),
    KB_GAP(1, 0, 3, 1, "dp"),
    KB_FONT(1, 9, 20, 14, "sp"),
    LEFT_WIDTH(2, 24, 72, 48, "dp"),
    LEFT_HEIGHT(2, 32, 112, 80, "dp"),
    LEFT_Y(2, 0, 100, 50, "%"),
    LEFT_INSET(2, 0, 24, 0, "dp"),
    RIGHT_WIDTH(3, 24, 72, 48, "dp"),
    RIGHT_HEIGHT(3, 24, 72, 48, "dp"),
    RIGHT_Y(3, 0, 100, 50, "%"),
    RIGHT_INSET(3, 0, 24, 4, "dp"),
    CURSOR_SIZE(4, 75, 200, 100, "%");

    public static final String BAR = "stream.drawer.shortcuts";
    public static final String TWO_ROWS = "stream.shortcuts.twoRows";
    public static final String PC = "stream.keyboard.pcLayout";
    public static final String HIDE_BAR = "stream.layout.hideBarWithKeyboard";
    public static final String FUNCTION_ROW = "stream.layout.functionRow";
    public static final String LOCK_MODS = "stream.layout.lockModifiers";
    public static final String RIGHT_DOCK = "stream.layout.rightDockVisible";
    public static final String LEFT_HANDLE_HIDDEN = "stream.layout.leftHandleHidden";
    public static final String HANDLE_AUTO_DIM = "stream.layout.handleAutoDim";
    public static final String BAR_COLLAPSED = "stream.layout.barCollapsed";
    public static final String DRAWER_OFFSET = "stream.layout.drawerOffsetDp";
    public static final int DRAWER_OFFSET_MIN_DP = -80;
    public static final int DRAWER_OFFSET_MAX_DP = 80;
    public static final String KEEP_KEYBOARD_ZOOM = "stream.keyboard.keepZoom";
    public static final String ORIENTATION_MODE = "stream.orientation.mode";
    public static final int ORIENTATION_SYSTEM_AUTO = 0;
    public static final int ORIENTATION_LANDSCAPE = 1;
    public static final int ORIENTATION_PORTRAIT = 2;
    public static final int ORIENTATION_STREAM_DEFAULT = 3;

    final int group, min, max, standard;
    final String unit;
    StreamLayout(int group, int min, int max, int standard, String unit) {
        this.group = group;
        this.min = min;
        this.max = max;
        this.standard = standard;
        this.unit = unit;
    }

    public String key() {
        return this == CURSOR_SIZE ? "stream.cursor.percent" : "stream.layout." + name().toLowerCase(Locale.ROOT);
    }

    public int read(SharedPreferences prefs) {
        return Math.max(min, Math.min(max, prefs.getInt(key(), standard)));
    }

    public void write(SharedPreferences prefs, int value) {
        int clamped = Math.max(min, Math.min(max, value));
        prefs.edit().putInt(key(), clamped).apply();
    }

    public static boolean barEnabled(SharedPreferences prefs) {
        if (prefs.contains(BAR)) {
            return prefs.getBoolean(BAR, true);
        }
        return !"off".equals(prefs.getString("bottom_shortcut_mode", "auto"))
                && prefs.getBoolean("checkbox_shortcut_rail", true);
    }

    public static void syncBarEnabled(SharedPreferences prefs, boolean enabled) {
        String currentMode = prefs.getString("bottom_shortcut_mode", "auto");
        String nextMode = enabled ? ("always".equals(currentMode) ? "always" : "auto") : "off";
        prefs.edit()
                .putBoolean(BAR, enabled)
                .putBoolean("checkbox_shortcut_rail", enabled)
                .putString("bottom_shortcut_mode", nextMode)
                .apply();
    }

    public static boolean rightDockEnabled(SharedPreferences prefs) {
        return prefs.getBoolean(RIGHT_DOCK, true);
    }

    public static boolean leftHandleHidden(SharedPreferences prefs) {
        return prefs.getBoolean(LEFT_HANDLE_HIDDEN, false);
    }

    public static boolean handleAutoDim(SharedPreferences prefs) {
        return prefs.getBoolean(HANDLE_AUTO_DIM, true);
    }

    public static boolean barCollapsed(SharedPreferences prefs) {
        return prefs.getBoolean(BAR_COLLAPSED, false);
    }

    public static int orientationMode(SharedPreferences prefs) {
        return prefs.getInt(ORIENTATION_MODE, ORIENTATION_STREAM_DEFAULT);
    }

    public static int drawerOffsetDp(SharedPreferences prefs) {
        return Math.max(DRAWER_OFFSET_MIN_DP,
                Math.min(DRAWER_OFFSET_MAX_DP, prefs.getInt(DRAWER_OFFSET, 0)));
    }

    public static void writeDrawerOffsetDp(SharedPreferences prefs, int valueDp) {
        int clamped = Math.max(DRAWER_OFFSET_MIN_DP,
                Math.min(DRAWER_OFFSET_MAX_DP, valueDp));
        prefs.edit().putInt(DRAWER_OFFSET, clamped).apply();
    }

    /**
     * Computes the vertical top margin (in pixels) for a floating edge control while
     * keeping it strictly above any bottom obstruction (IME / PC keyboard + shortcut bar).
     */
    public static int computeEdgeControlTopMargin(
            int windowHeight, int controlHeight, int yPercent, int bottomObstructionPx) {
        int safeWindowHeight = Math.max(0, windowHeight);
        int safeControlHeight = Math.max(0, controlHeight);
        int clampedPercent = Math.max(0, Math.min(100, yPercent));
        int desiredTop = Math.max(0, safeWindowHeight - safeControlHeight) * clampedPercent / 100;
        if (bottomObstructionPx <= 0) {
            return desiredTop;
        }
        int maxAllowedTop = Math.max(0, safeWindowHeight - bottomObstructionPx - safeControlHeight);
        return Math.min(desiredTop, maxAllowedTop);
    }

    /**
     * Computes the maximum allowed height (in pixels) for a scrollable floating edge dock
     * so it fits above any bottom obstruction (IME / PC keyboard + shortcut bar).
     */
    public static int computeEdgeControlMaxHeight(
            int windowHeight, int minControlHeight, int bottomObstructionPx) {
        int safeWindowHeight = Math.max(0, windowHeight);
        int available = Math.max(0, safeWindowHeight - Math.max(0, bottomObstructionPx));
        if (available <= 0) {
            return Math.min(safeWindowHeight, Math.max(0, minControlHeight));
        }
        return available;
    }
}
