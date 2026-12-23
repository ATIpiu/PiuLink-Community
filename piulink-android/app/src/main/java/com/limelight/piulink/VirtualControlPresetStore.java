package com.limelight.piulink;

import android.content.Context;
import android.content.SharedPreferences;

import com.limelight.binding.input.virtual_controller.VirtualControllerLayoutPresets;
import com.limelight.piulink.virtualkeys.VirtualKeyLayoutStore;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.HashSet;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;
import java.util.TreeMap;
import java.util.UUID;

/**
 * Named, user-created presets for the virtual gamepad and virtual keys.
 *
 * Built-in presets remain owned by their existing stores. This class only holds
 * user presets plus the id of the user preset that is currently active (if any).
 */
public final class VirtualControlPresetStore {
    public enum Kind {
        GAMEPAD("gamepad"),
        KEYS("keys");

        public final String id;

        Kind(String id) {
            this.id = id;
        }
    }

    public static final class Preset {
        public final String id;
        public final String name;
        public final String data;

        Preset(String id, String name, String data) {
            this.id = id;
            this.name = name;
            this.data = data;
        }

        JSONObject toJson() throws JSONException {
            JSONObject object = new JSONObject();
            object.put("id", id);
            object.put("name", name);
            object.put("data", data);
            return object;
        }
    }

    public static final class ImportPreset {
        public final String name;
        public final String data;

        ImportPreset(String name, String data) {
            this.name = name;
            this.data = data;
        }
    }

    public static final String FORMAT = "piulink-virtual-control-preset";
    public static final int VERSION = 1;
    public static final int MAX_NAME_LENGTH = 24;
    public static final int MAX_IMPORT_PRESETS = 50;
    public static final String MIME_TYPE = "application/json";

    private static final String PREFS_NAME = "piulink_virtual_control_presets_v1";
    private static final String KEY_PRESETS_PREFIX = "presets_";
    private static final String KEY_ACTIVE_PREFIX = "active_";
    private static final String CUSTOM_LAYOUT_NAME = "自定义布局";
    private static final int MIN_GAMEPAD_ELEMENT_ID = 1;
    private static final int MAX_GAMEPAD_ELEMENT_ID = 16;
    private static final String[] CONFIG_KEYS = {"LEFT", "TOP", "WIDTH", "HEIGHT"};

    private VirtualControlPresetStore() {}

    private static SharedPreferences prefs(Context context) {
        return context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
    }

    private static String presetsKey(Kind kind) {
        return KEY_PRESETS_PREFIX + kind.id;
    }

    private static String activeKey(Kind kind) {
        return KEY_ACTIVE_PREFIX + kind.id;
    }

    public static List<Preset> getUserPresets(Context context, Kind kind) {
        List<Preset> result = new ArrayList<>();
        String raw = prefs(context).getString(presetsKey(kind), "[]");
        try {
            JSONArray array = new JSONArray(raw);
            for (int i = 0; i < array.length(); i++) {
                JSONObject object = array.optJSONObject(i);
                if (object == null) continue;
                String id = object.optString("id", "");
                String name = object.optString("name", "");
                String data = object.optString("data", "");
                if (!id.isEmpty() && !name.isEmpty() && !data.isEmpty()) {
                    result.add(new Preset(id, name, data));
                }
            }
        } catch (JSONException ignored) {
        }
        return result;
    }

    public static String getActivePresetId(Context context, Kind kind) {
        return prefs(context).getString(activeKey(kind), "");
    }

    public static void setActivePresetId(Context context, Kind kind, String id) {
        prefs(context).edit().putString(activeKey(kind), id == null ? "" : id).apply();
    }

    public static void clearActivePresetId(Context context, Kind kind) {
        prefs(context).edit().remove(activeKey(kind)).apply();
    }

    /**
     * Returns the user preset name only while the current snapshot still equals
     * that preset. Once the user moves/resizes a control we fall back to the
     * existing built-in/custom name instead of showing a stale preset name.
     */
    public static String getDisplayName(Context context, Kind kind, String fallbackName, String currentData) {
        if (currentData == null) return fallbackName;
        String activeId = getActivePresetId(context, kind);
        if (activeId.isEmpty()) return fallbackName;
        for (Preset preset : getUserPresets(context, kind)) {
            if (!preset.id.equals(activeId)) continue;
            try {
                String normalized = normalizePresetData(kind, currentData);
                if (preset.data.equals(normalized)) return preset.name;
            } catch (JSONException ignored) {
                return fallbackName;
            }
        }
        return fallbackName;
    }

    public static String validateName(Context context, Kind kind, String rawName) {
        String name = cleanName(rawName);
        if (name.isEmpty()) return "请输入预设名称";
        if (name.length() > MAX_NAME_LENGTH) return "预设名称不能超过 " + MAX_NAME_LENGTH + " 个字符";
        for (int i = 0; i < name.length(); i++) {
            char c = name.charAt(i);
            if (c == '\n' || c == '\r' || c == '\t') return "预设名称不能包含换行或制表符";
        }
        String folded = fold(name);
        for (String reserved : reservedNames(kind)) {
            if (fold(reserved).equals(folded)) {
                return "该名称是内置预设名称，请换一个名称";
            }
        }
        for (Preset existing : getUserPresets(context, kind)) {
            if (fold(existing.name).equals(folded)) return "已存在同名预设，请换一个名称";
        }
        return null;
    }

    public static Preset addPreset(Context context, Kind kind, String rawName, String rawData)
            throws JSONException {
        String name = cleanName(rawName);
        String error = validateName(context, kind, name);
        if (error != null) throw new JSONException(error);
        String data = normalizePresetData(kind, rawData);
        List<Preset> presets = getUserPresets(context, kind);
        Preset preset = new Preset(newPresetId(), name, data);
        presets.add(preset);
        savePresetsAndActive(context, kind, presets, preset.id);
        return preset;
    }

    public static boolean deletePreset(Context context, Kind kind, String id) {
        if (id == null || id.isEmpty()) return false;
        List<Preset> presets = getUserPresets(context, kind);
        boolean found = false;
        for (int i = presets.size() - 1; i >= 0; i--) {
            if (presets.get(i).id.equals(id)) {
                presets.remove(i);
                found = true;
            }
        }
        if (!found) return false;
        savePresetsAndActive(context, kind, presets, null);
        return true;
    }

    public static String exportJson(Kind kind, String name, String rawData) throws JSONException {
        String data = normalizePresetData(kind, rawData);
        JSONObject root = new JSONObject();
        root.put("format", FORMAT);
        root.put("version", VERSION);
        root.put("kind", kind.id);
        JSONArray presets = new JSONArray();
        JSONObject preset = new JSONObject();
        preset.put("name", cleanName(name));
        preset.put("data", data);
        presets.put(preset);
        root.put("presets", presets);
        return root.toString(2);
    }

    /**
     * Validates the complete file before touching SharedPreferences, so a corrupt
     * import cannot partially overwrite the user's preset list.
     */
    public static List<Preset> importPresets(Context context, Kind kind, String rawJson)
            throws JSONException {
        List<ImportPreset> incoming = parseImportJson(kind, rawJson);
        List<Preset> presets = getUserPresets(context, kind);
        Set<String> usedNames = new HashSet<>();
        for (String reserved : reservedNames(kind)) usedNames.add(fold(reserved));
        for (Preset existing : presets) usedNames.add(fold(existing.name));
        List<Preset> added = new ArrayList<>();
        for (ImportPreset importPreset : incoming) {
            String uniqueName = uniqueName(importPreset.name, usedNames);
            usedNames.add(fold(uniqueName));
            Preset preset = new Preset(newPresetId(), uniqueName, importPreset.data);
            presets.add(preset);
            added.add(preset);
        }
        if (added.isEmpty()) throw new JSONException("预设文件中没有可导入的预设");
        savePresetsAndActive(context, kind, presets, added.get(added.size() - 1).id);
        return added;
    }

    public static List<ImportPreset> parseImportJson(Kind kind, String rawJson) throws JSONException {
        if (rawJson == null || rawJson.trim().isEmpty()) {
            throw new JSONException("预设文件为空");
        }
        JSONObject root;
        try {
            root = new JSONObject(rawJson);
        } catch (JSONException e) {
            throw new JSONException("预设文件格式无效");
        }
        if (!FORMAT.equals(root.optString("format", ""))) {
            throw new JSONException("这不是 PiuLink 虚拟控件预设文件");
        }
        if (root.optInt("version", -1) != VERSION) {
            throw new JSONException("不支持的预设文件版本");
        }
        String fileKind = root.optString("kind", "");
        if (!kind.id.equals(fileKind)) {
            throw new JSONException(kind == Kind.GAMEPAD
                    ? "这不是虚拟手柄预设文件" : "这不是虚拟按键预设文件");
        }
        JSONArray array = root.optJSONArray("presets");
        if (array == null || array.length() == 0) {
            throw new JSONException("预设文件中没有预设");
        }
        if (array.length() > MAX_IMPORT_PRESETS) {
            throw new JSONException("一次最多导入 " + MAX_IMPORT_PRESETS + " 个预设");
        }
        List<ImportPreset> result = new ArrayList<>();
        for (int i = 0; i < array.length(); i++) {
            JSONObject object = array.optJSONObject(i);
            if (object == null) throw new JSONException("预设文件内容无效");
            String name = cleanImportedName(object.optString("name", ""));
            if (name.isEmpty()) name = "导入预设";
            String data = normalizePresetData(kind, object.optString("data", ""));
            result.add(new ImportPreset(name, data));
        }
        return result;
    }

    public static String normalizePresetData(Kind kind, String rawData) throws JSONException {
        if (kind == Kind.GAMEPAD) return normalizeGamepadData(rawData);
        return VirtualKeyLayoutStore.normalizeLayoutSnapshot(rawData);
    }

    /**
     * Canonical gamepad snapshot:
     * [{"id":1,"LEFT":..,"TOP":..,"WIDTH":..,"HEIGHT":..}, ...] sorted by id.
     */
    public static String normalizeGamepadData(String rawData) throws JSONException {
        if (rawData == null || rawData.trim().isEmpty()) {
            throw new JSONException("预设内容为空");
        }
        JSONArray input;
        try {
            input = new JSONArray(rawData);
        } catch (JSONException e) {
            throw new JSONException("虚拟手柄预设内容无效");
        }
        if (input.length() == 0) throw new JSONException("虚拟手柄预设内容为空");
        TreeMap<Integer, JSONObject> sorted = new TreeMap<>();
        for (int i = 0; i < input.length(); i++) {
            JSONObject source = input.optJSONObject(i);
            if (source == null) throw new JSONException("虚拟手柄预设内容无效");
            int id = source.optInt("id", -1);
            if (id < MIN_GAMEPAD_ELEMENT_ID || id > MAX_GAMEPAD_ELEMENT_ID) {
                throw new JSONException("虚拟手柄预设包含无效控件");
            }
            if (sorted.containsKey(id)) throw new JSONException("虚拟手柄预设包含重复控件");
            JSONObject entry = new JSONObject();
            entry.put("id", id);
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
            sorted.put(id, entry);
        }
        JSONArray output = new JSONArray();
        for (JSONObject entry : sorted.values()) output.put(entry);
        return output.toString();
    }

    public static String suggestedFileName(Kind kind, String presetName) {
        String safe = cleanName(presetName);
        StringBuilder builder = new StringBuilder();
        for (int i = 0; i < safe.length(); i++) {
            char c = safe.charAt(i);
            if (c == '\\' || c == '/' || c == ':' || c == '*' || c == '?'
                    || c == '"' || c == '<' || c == '>' || c == '|') {
                builder.append('_');
            } else {
                builder.append(c);
            }
        }
        String slug = builder.toString().trim();
        if (slug.isEmpty()) slug = "preset";
        return "piulink-" + kind.id + "-" + slug + ".json";
    }

    private static void savePresetsAndActive(Context context, Kind kind, List<Preset> presets, String activeId) {
        JSONArray array = new JSONArray();
        for (Preset preset : presets) {
            try {
                array.put(preset.toJson());
            } catch (JSONException ignored) {
            }
        }
        SharedPreferences.Editor editor = prefs(context).edit()
                .putString(presetsKey(kind), array.toString());
        if (activeId == null) {
            editor.remove(activeKey(kind));
        } else {
            editor.putString(activeKey(kind), activeId);
        }
        editor.apply();
    }

    private static String newPresetId() {
        return "vp_" + UUID.randomUUID().toString().replace("-", "").substring(0, 12);
    }

    private static Set<String> reservedNames(Kind kind) {
        LinkedHashSet<String> names = new LinkedHashSet<>();
        if (kind == Kind.GAMEPAD) {
            for (String name : VirtualControllerLayoutPresets.names()) names.add(name);
        } else {
            for (String name : VirtualKeyLayoutStore.getLayoutPresetNames()) names.add(name);
        }
        names.add(CUSTOM_LAYOUT_NAME);
        return names;
    }

    private static String uniqueName(String desired, Set<String> usedNames) {
        String name = cleanName(desired);
        if (name.isEmpty()) name = "导入预设";
        if (name.length() > MAX_NAME_LENGTH) name = name.substring(0, MAX_NAME_LENGTH).trim();
        if (!usedNames.contains(fold(name))) return name;
        int suffix = 2;
        while (true) {
            String suffixText = " (" + suffix + ")";
            int maxBase = Math.max(1, MAX_NAME_LENGTH - suffixText.length());
            String base = name.length() > maxBase ? name.substring(0, maxBase).trim() : name;
            String candidate = base + suffixText;
            if (!usedNames.contains(fold(candidate))) return candidate;
            suffix++;
        }
    }

    private static String cleanImportedName(String rawName) {
        String name = cleanName(rawName);
        if (name.length() > MAX_NAME_LENGTH) name = name.substring(0, MAX_NAME_LENGTH).trim();
        return name;
    }

    private static String cleanName(String rawName) {
        if (rawName == null) return "";
        String name = rawName.trim();
        StringBuilder builder = new StringBuilder(name.length());
        for (int i = 0; i < name.length(); i++) {
            char c = name.charAt(i);
            if (c == '\n' || c == '\r' || c == '\t') builder.append(' ');
            else builder.append(c);
        }
        return builder.toString().trim();
    }

    private static String fold(String value) {
        return value == null ? "" : value.toLowerCase(Locale.ROOT);
    }
}
