package com.limelight.binding.input.virtual_controller;

import android.app.Activity;
import android.content.Context;
import android.content.SharedPreferences;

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
            result.put(id, entry);
        }
        return result;
    }
}
