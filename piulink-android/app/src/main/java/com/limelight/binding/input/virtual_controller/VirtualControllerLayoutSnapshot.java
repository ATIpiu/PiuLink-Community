package com.limelight.binding.input.virtual_controller;

import android.app.Activity;
import android.content.Context;
import android.content.SharedPreferences;
import android.os.Build;
import android.view.DisplayCutout;
import android.view.View;
import android.view.WindowInsets;
import android.widget.FrameLayout;

import com.limelight.R;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.Comparator;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;

/**
 * Reads and restores a complete gamepad layout through the same OSC preference
 * store used by the built-in presets. Kept in this package because the
 * controller's element ids and editing mode are intentionally package-private.
 */
public final class VirtualControllerLayoutSnapshot {
    private static final String[] CONFIG_KEYS = {"LEFT", "TOP", "WIDTH", "HEIGHT"};
    private static final String KEY_LAYOUT_PRESET = "layout_preset";
    private static final int MIN_ELEMENT_ID = 1;
    private static final int MAX_ELEMENT_ID = 16;

    private VirtualControllerLayoutSnapshot() {}

    /**
     * Captures a built-in layout without changing the user's active layout preferences.
     */
    public static String createBuiltInSnapshot(Context context, int presetIndex) throws JSONException {
        VirtualController controller = createDummyController(context);
        VirtualControllerConfigurationLoader.createDefaultLayout(controller, context);
        VirtualControllerConfigurationLoader.applyLayoutPresetInMemory(controller, presetIndex);
        return capture(controller);
    }

    /**
     * Captures whatever layout is currently stored (built-in or custom) without writing prefs.
     */
    public static String captureSavedLayout(Context context) throws JSONException {
        VirtualController controller = createDummyController(context);
        VirtualControllerConfigurationLoader.createDefaultLayout(controller, context);
        VirtualControllerConfigurationLoader.loadFromPreferences(controller, context);
        return capture(controller);
    }

    private static VirtualController createDummyController(Context context) {
        FrameLayout container = new FrameLayout(context);
        final int width = resolveContainerWidth(context);
        final int height = resolveContainerHeight(context);
        final int safeLeft = resolveSafeInsetLeft(context);
        final int safeRight = resolveSafeInsetRight(context);
        final int bottomClearance = resolveBottomClearance(context);
        // A detached FrameLayout has no window insets or laid-out size. Mirror the
        // live stream container so seeded snapshots match layouts applied by the
        // controller itself (including the bottom shortcut bar clearance).
        return new VirtualController(null, container, context) {
            @Override
            public int getContainerWidth() {
                return width > 0 ? width : super.getContainerWidth();
            }

            @Override
            public int getContainerHeight() {
                return height > 0 ? height : super.getContainerHeight();
            }

            @Override
            public int getSafeInsetLeft() {
                return safeLeft;
            }

            @Override
            public int getSafeInsetRight() {
                return safeRight;
            }

            @Override
            public int getEffectiveBottomClearance() {
                return bottomClearance;
            }
        };
    }

    private static View streamStage(Context context) {
        if (context instanceof Activity) {
            return ((Activity) context).findViewById(R.id.streamVideoStage);
        }
        return null;
    }

    private static int resolveContainerWidth(Context context) {
        View stage = streamStage(context);
        if (stage != null && stage.getWidth() > 0) return stage.getWidth();
        return context.getResources().getDisplayMetrics().widthPixels;
    }

    private static int resolveContainerHeight(Context context) {
        View stage = streamStage(context);
        if (stage != null && stage.getHeight() > 0) return stage.getHeight();
        return context.getResources().getDisplayMetrics().heightPixels;
    }

    private static int resolveSafeInsetLeft(Context context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) return 0;
        DisplayCutout cutout = displayCutout(context);
        return cutout == null ? 0 : cutout.getSafeInsetLeft();
    }

    private static int resolveSafeInsetRight(Context context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) return 0;
        DisplayCutout cutout = displayCutout(context);
        return cutout == null ? 0 : cutout.getSafeInsetRight();
    }

    private static DisplayCutout displayCutout(Context context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) return null;
        View stage = streamStage(context);
        if (stage == null) return null;
        WindowInsets insets = stage.getRootWindowInsets();
        return insets == null ? null : insets.getDisplayCutout();
    }

    private static int resolveBottomClearance(Context context) {
        int safeBottom = 0;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            DisplayCutout cutout = displayCutout(context);
            if (cutout != null) safeBottom = cutout.getSafeInsetBottom();
        }

        int barClearance = 0;
        if (context instanceof Activity) {
            View bar = ((Activity) context).findViewById(R.id.bottomShortcutBar);
            if (bar != null && bar.getVisibility() == View.VISIBLE) {
                View stage = streamStage(context);
                float density = context.getResources().getDisplayMetrics().density;
                if (stage != null && stage.getHeight() > 0) {
                    // Match VirtualController.getEffectiveBottomClearance(): streamVideoStage
                    // already sits above bottomShortcutBar, so only reserve a small 8dp breathing clearance.
                    barClearance = Math.round(8f * density);
                } else {
                    barClearance = bar.getHeight() > 0
                            ? bar.getHeight()
                            : Math.round(56f * density);
                }
            }
        }
        return Math.max(safeBottom, barClearance);
    }

    public static String capture(VirtualController controller) throws JSONException {
        List<VirtualControllerElement> elements = new ArrayList<>(controller.getElements());
        elements.sort(Comparator.comparingInt(element -> element.elementId));
        JSONArray output = new JSONArray();
        for (VirtualControllerElement element : elements) {
            JSONObject config = element.getConfiguration();
            JSONObject entry = new JSONObject();
            entry.put("id", element.elementId);
            for (String key : CONFIG_KEYS) {
                entry.put(key, config.getInt(key));
            }
            copyContainer(config, entry);
            output.put(entry);
        }
        return output.toString();
    }

    public static void apply(VirtualController controller, Context context, String rawData)
            throws JSONException {
        TreeMap<Integer, JSONObject> entries = parse(rawData);
        SharedPreferences.Editor editor = context
                .getSharedPreferences(VirtualControllerConfigurationLoader.OSC_PREFERENCE,
                        Activity.MODE_PRIVATE)
                .edit()
                .clear();
        for (Map.Entry<Integer, JSONObject> entry : entries.entrySet()) {
            editor.putString(String.valueOf(entry.getKey()), entry.getValue().toString());
        }
        // Must stay in sync with VirtualControllerConfigurationLoader.KEY_LAYOUT_PRESET.
        editor.putInt(KEY_LAYOUT_PRESET, VirtualControllerLayoutPresets.PRESET_CUSTOM);
        editor.apply();
        controller.currentMode = VirtualController.ControllerMode.Active;
        controller.refreshLayout();
        controller.show();
    }

    public static void copyContainer(JSONObject source, JSONObject entry) throws JSONException {
        if (!source.has("BASE_WIDTH") && !source.has("BASE_HEIGHT")) return;
        int w = source.optInt("BASE_WIDTH");
        int h = source.optInt("BASE_HEIGHT");
        if (w <= 0 || h <= 0) throw new JSONException("Invalid gamepad container");
        entry.put("BASE_WIDTH", w);
        entry.put("BASE_HEIGHT", h);
    }

    // Position within the free space, not the whole screen: edge-anchored
    // buttons stay on-screen. A uniform scale keeps a stick circular.
    public static int[] restoreBox(JSONObject config, int width, int height) throws JSONException {
        int left = config.getInt("LEFT"), top = config.getInt("TOP");
        int w = config.getInt("WIDTH"), h = config.getInt("HEIGHT");
        int baseW = config.optInt("BASE_WIDTH"), baseH = config.optInt("BASE_HEIGHT");
        if (baseW <= 0 || baseH <= 0 || width <= 0 || height <= 0
                || (baseW == width && baseH == height)) {
            return new int[]{left, top, w, h};
        }
        double scale = Math.min(width / (double) baseW, height / (double) baseH);
        int outW = Math.max(20, (int) Math.min(width, Math.round(w * scale)));
        int outH = Math.max(20, (int) Math.min(height, Math.round(h * scale)));
        int x = (int) Math.round(Math.max(0, Math.min(1, left / (double) Math.max(1, baseW - w)))
                * Math.max(0, width - outW));
        int y = (int) Math.round(Math.max(0, Math.min(1, top / (double) Math.max(1, baseH - h)))
                * Math.max(0, height - outH));
        return new int[]{x, y, outW, outH};
    }

    private static TreeMap<Integer, JSONObject> parse(String rawData) throws JSONException {
        if (rawData == null || rawData.trim().isEmpty()) {
            throw new JSONException("虚拟手柄预设内容为空");
        }
        JSONArray input;
        try {
            input = new JSONArray(rawData);
        } catch (JSONException e) {
            throw new JSONException("虚拟手柄预设内容无效");
        }
        if (input.length() == 0) throw new JSONException("虚拟手柄预设内容为空");
        TreeMap<Integer, JSONObject> result = new TreeMap<>();
        for (int i = 0; i < input.length(); i++) {
            JSONObject source = input.optJSONObject(i);
            if (source == null) throw new JSONException("虚拟手柄预设内容无效");
            int id = source.optInt("id", -1);
            if (id < MIN_ELEMENT_ID || id > MAX_ELEMENT_ID) {
                throw new JSONException("虚拟手柄预设包含无效控件");
            }
            if (result.containsKey(id)) throw new JSONException("虚拟手柄预设包含重复控件");
            JSONObject entry = new JSONObject();
            for (String key : CONFIG_KEYS) {
                if (!source.has(key)) throw new JSONException("虚拟手柄预设内容不完整");
                int value = source.optInt(key, Integer.MIN_VALUE);
                if (value == Integer.MIN_VALUE || value < 0) {
                    throw new JSONException("虚拟手柄预设控件尺寸无效");
                }
                if (("WIDTH".equals(key) || "HEIGHT".equals(key)) && value == 0) {
                    throw new JSONException("虚拟手柄预设控件尺寸无效");
                }
                entry.put(key, value);
            }
            copyContainer(source, entry);
            result.put(id, entry);
        }
        return result;
    }
}
