package com.limelight.piulink;

import android.content.Context;
import android.content.SharedPreferences;

import com.limelight.binding.input.virtual_controller.VirtualControllerConfigurationLoader;
import com.limelight.binding.input.virtual_controller.VirtualControllerLayoutPresets;
import com.limelight.binding.input.virtual_controller.VirtualControllerLayoutSnapshot;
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
 * Persistent preset list for both virtual control modes.
 *
 * Built-in layouts are seeded as ordinary editable/deletable records the first
 * time this version runs. Existing named presets and the currently stored
 * layout are migrated without losing the user's selection.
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
    private static final String KEY_RECORDS_PREFIX = "records_";
    private static final String KEY_ACTIVE_PREFIX = "active_";
    private static final String KEY_SEEDED_PREFIX = "seeded_";
    private static final String KEY_BUILTIN_COUNT_PREFIX = "builtin_count_";
    private static final String CUSTOM_LAYOUT_NAME = "自定义布局";
    private static final int MIN_GAMEPAD_ELEMENT_ID = 1;
    private static final int MAX_GAMEPAD_ELEMENT_ID = 16;
    private static final String[] CONFIG_KEYS = {"LEFT", "TOP", "WIDTH", "HEIGHT"};
    private static final Object SEED_LOCK = new Object();

    private VirtualControlPresetStore() {}

    private static SharedPreferences prefs(Context context) {
        return context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
    }

    private static String recordsKey(Kind kind) {
        return KEY_RECORDS_PREFIX + kind.id;
    }

    private static String seededKey(Kind kind) {
        return KEY_SEEDED_PREFIX + kind.id;
    }

    private static String builtinCountKey(Kind kind) {
        return KEY_BUILTIN_COUNT_PREFIX + kind.id;
    }

    private static String legacyPresetsKey(Kind kind) {
        return KEY_PRESETS_PREFIX + kind.id;
    }

    private static String activeKey(Kind kind) {
        return KEY_ACTIVE_PREFIX + kind.id;
    }

    private static String builtinId(Kind kind, int index) {
        return "builtin_" + kind.id + "_" + index;
    }

    /**
     * Seeds built-ins and migrates the legacy user-only store once per mode.
     */
    public static void ensureSeeded(Context context, Kind kind) {
        SharedPreferences preferences = prefs(context);
        int currentBuiltinCount = kind == Kind.GAMEPAD
                ? VirtualControllerLayoutPresets.count()
                : VirtualKeyLayoutStore.getLayoutPresetCount();
        if (preferences.getBoolean(seededKey(kind), false)) {
            if (preferences.getInt(builtinCountKey(kind), 0) >= currentBuiltinCount) {
                return;
            }
            synchronized (SEED_LOCK) {
                if (preferences.getInt(builtinCountKey(kind), 0) >= currentBuiltinCount) {
                    return;
                }
                try {
                    String rawExisting = preferences.getString(recordsKey(kind), "[]");
                    boolean rawCorrupt = false;
                    try {
                        new JSONArray(rawExisting);
                    } catch (JSONException parseErr) {
                        rawCorrupt = true;
                    }
                    if (rawCorrupt && rawExisting != null && !rawExisting.trim().isEmpty()) {
                        preferences.edit()
                                .putString(recordsKey(kind) + "_corrupt_backup", rawExisting)
                                .apply();
                    }
                    List<Preset> existing = loadRecords(context, kind);
                    List<Preset> builtins = buildBuiltInPresets(context, kind);
                    Set<String> usedNames = new HashSet<>();
                    for (Preset p : existing) usedNames.add(fold(p.name));
                    boolean changed = false;
                    for (Preset b : builtins) {
                        if (findById(existing, b.id) == null) {
                            String name = uniqueName(b.name, usedNames);
                            usedNames.add(fold(name));
                            existing.add(new Preset(b.id, name, b.data));
                            changed = true;
                        }
                    }
                    if (changed) {
                        String activeId = preferences.getString(activeKey(kind), "");
                        if ((activeId == null || activeId.isEmpty() || findById(existing, activeId) == null)
                                && !existing.isEmpty()) {
                            activeId = existing.get(0).id;
                        }
                        saveRecordsAndActive(context, kind, existing, activeId, true);
                    }
                    preferences.edit().putInt(builtinCountKey(kind), currentBuiltinCount).apply();
                } catch (JSONException ignored) {
                }
            }
            return;
        }
        synchronized (SEED_LOCK) {
            if (preferences.getBoolean(seededKey(kind), false)) return;
            try {
                List<Preset> records = buildBuiltInPresets(context, kind);
                Set<String> usedNames = new HashSet<>();
                for (Preset preset : records) usedNames.add(fold(preset.name));
                migrateLegacyUserPresets(preferences, kind, records, usedNames);

                String currentData = captureCurrentData(context, kind);
                String oldActive = preferences.getString(activeKey(kind), "");
                String activeId = "";
                Preset oldActivePreset = findById(records, oldActive);
                if (oldActivePreset != null && currentData != null
                        && oldActivePreset.data.equals(currentData)) {
                    activeId = oldActivePreset.id;
                }
                if (activeId.isEmpty() && currentData != null) {
                    for (Preset preset : records) {
                        if (preset.data.equals(currentData)) {
                            activeId = preset.id;
                            break;
                        }
                    }
                }
                int legacyPreset = kind == Kind.GAMEPAD
                        ? VirtualControllerConfigurationLoader.getLayoutPreset(context)
                        : VirtualKeyLayoutStore.getLayoutPreset(context);
                if (activeId.isEmpty() && legacyPreset >= 0 && legacyPreset < currentBuiltinCount) {
                    String id = builtinId(kind, legacyPreset);
                    if (findById(records, id) != null) activeId = id;
                }
                if (activeId.isEmpty() && currentData != null) {
                    String name = uniqueName(CUSTOM_LAYOUT_NAME, usedNames);
                    usedNames.add(fold(name));
                    Preset custom = new Preset(newPresetId(), name, currentData);
                    records.add(custom);
                    activeId = custom.id;
                }
                if (activeId.isEmpty() && !records.isEmpty()) activeId = records.get(0).id;

                saveRecordsAndActive(context, kind, records, activeId, true);
                preferences.edit().putInt(builtinCountKey(kind), currentBuiltinCount).apply();
            } catch (JSONException e) {
                throw new IllegalStateException("无法初始化虚拟控件预设", e);
            }
        }
    }

    private static List<Preset> buildBuiltInPresets(Context context, Kind kind) throws JSONException {
        List<Preset> result = new ArrayList<>();
        if (kind == Kind.GAMEPAD) {
            String[] names = VirtualControllerLayoutPresets.names();
            for (int i = 0; i < names.length; i++) {
                String data = normalizeGamepadData(
                        VirtualControllerLayoutSnapshot.createBuiltInSnapshot(context, i));
                result.add(new Preset(builtinId(kind, i), names[i], data));
            }
        } else {
            String[] names = VirtualKeyLayoutStore.getLayoutPresetNames();
            for (int i = 0; i < names.length; i++) {
                String raw = VirtualKeyLayoutStore.serialize(
                        VirtualKeyLayoutStore.layoutForPreset(i));
                result.add(new Preset(builtinId(kind, i), names[i],
                        VirtualKeyLayoutStore.normalizeLayoutSnapshot(raw)));
            }
        }
        return result;
    }

    private static void migrateLegacyUserPresets(SharedPreferences preferences, Kind kind,
                                                 List<Preset> records, Set<String> usedNames) {
        String raw = preferences.getString(legacyPresetsKey(kind), "[]");
        try {
            JSONArray array = new JSONArray(raw);
            for (int i = 0; i < array.length(); i++) {
                JSONObject object = array.optJSONObject(i);
                if (object == null) continue;
                String id = object.optString("id", "");
                String name = cleanName(object.optString("name", ""));
                String data = object.optString("data", "");
                if (id.isEmpty() || name.isEmpty() || data.isEmpty()) continue;
                try {
                    String normalized = normalizePresetData(kind, data);
                    if (findById(records, id) != null) id = newPresetId();
                    String unique = uniqueName(name, usedNames);
                    usedNames.add(fold(unique));
                    records.add(new Preset(id, unique, normalized));
                } catch (JSONException ignored) {
                }
            }
        } catch (JSONException ignored) {
        }
    }

    private static String captureCurrentData(Context context, Kind kind) {
        try {
            if (kind == Kind.GAMEPAD) {
                return normalizeGamepadData(
                        VirtualControllerLayoutSnapshot.captureSavedLayout(context));
            }
            return normalizePresetData(kind, VirtualKeyLayoutStore.serialize(
                    VirtualKeyLayoutStore.loadLayout(context)));
        } catch (JSONException e) {
            return null;
        }
    }

    private static List<Preset> loadRecords(Context context, Kind kind) {
        List<Preset> result = new ArrayList<>();
        String raw = prefs(context).getString(recordsKey(kind), "[]");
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

    public static List<Preset> getPresets(Context context, Kind kind) {
        ensureSeeded(context, kind);
        return loadRecords(context, kind);
    }

    public static String getActivePresetId(Context context, Kind kind) {
        return prefs(context).getString(activeKey(kind), "");
    }

    public static Preset getActivePreset(Context context, Kind kind) {
        ensureSeeded(context, kind);
        return findById(loadRecords(context, kind), getActivePresetId(context, kind));
    }

    public static String getActivePresetName(Context context, Kind kind, String fallbackName) {
        Preset preset = getActivePreset(context, kind);
        return preset == null ? fallbackName : preset.name;
    }

    public static void setActivePresetId(Context context, Kind kind, String id) {
        prefs(context).edit().putString(activeKey(kind), id == null ? "" : id).apply();
    }

    public static void clearActivePresetId(Context context, Kind kind) {
        prefs(context).edit().remove(activeKey(kind)).apply();
    }

    /**
     * Kept for compatibility; the active record now always owns the live layout.
     */
    public static String getDisplayName(Context context, Kind kind, String fallbackName,
                                        String currentData) {
        return getActivePresetName(context, kind, fallbackName);
    }

    public static String validateName(Context context, Kind kind, String rawName) {
        return validateName(context, kind, rawName, null);
    }

    public static String validateName(Context context, Kind kind, String rawName,
                                      String excludeId) {
        String name = cleanName(rawName);
        if (name.isEmpty()) return "请输入预设名称";
        if (name.length() > MAX_NAME_LENGTH) {
            return "预设名称不能超过 " + MAX_NAME_LENGTH + " 个字符";
        }
        for (int i = 0; i < name.length(); i++) {
            char c = name.charAt(i);
            if (c == '\n' || c == '\r' || c == '\t') return "预设名称不能包含换行或制表符";
        }
        String folded = fold(name);
        for (Preset existing : getPresets(context, kind)) {
            if (excludeId != null && existing.id.equals(excludeId)) continue;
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
        List<Preset> presets = loadRecords(context, kind);
        Preset preset = new Preset(newPresetId(), name, data);
        presets.add(preset);
        saveRecordsAndActive(context, kind, presets, preset.id);
        return preset;
    }

    public static boolean renamePreset(Context context, Kind kind, String id, String rawName)
            throws JSONException {
        ensureSeeded(context, kind);
        String name = cleanName(rawName);
        String error = validateName(context, kind, name, id);
        if (error != null) throw new JSONException(error);
        List<Preset> presets = loadRecords(context, kind);
        boolean changed = false;
        for (int i = 0; i < presets.size(); i++) {
            Preset preset = presets.get(i);
            if (preset.id.equals(id)) {
                presets.set(i, new Preset(preset.id, name, preset.data));
                changed = true;
                break;
            }
        }
        if (!changed) return false;
        saveRecordsAndActive(context, kind, presets, getActivePresetId(context, kind));
        return true;
    }

    public static boolean updatePresetData(Context context, Kind kind, String id, String rawData)
            throws JSONException {
        if (id == null || id.isEmpty()) return false;
        ensureSeeded(context, kind);
        String data = normalizePresetData(kind, rawData);
        List<Preset> presets = loadRecords(context, kind);
        boolean changed = false;
        for (int i = 0; i < presets.size(); i++) {
            Preset preset = presets.get(i);
            if (preset.id.equals(id)) {
                if (!preset.data.equals(data)) {
                    presets.set(i, new Preset(preset.id, preset.name, data));
                }
                changed = true;
                break;
            }
        }
        if (!changed) return false;
        saveRecordsAndActive(context, kind, presets, getActivePresetId(context, kind));
        return true;
    }

    public static boolean deletePreset(Context context, Kind kind, String id) {
        if (id == null || id.isEmpty()) return false;
        ensureSeeded(context, kind);
        List<Preset> presets = loadRecords(context, kind);
        if (presets.size() <= 1) return false;
        int index = -1;
        for (int i = 0; i < presets.size(); i++) {
            if (presets.get(i).id.equals(id)) {
                index = i;
                break;
            }
        }
        if (index < 0) return false;
        String activeId = getActivePresetId(context, kind);
        presets.remove(index);
        if (activeId == null || activeId.isEmpty() || activeId.equals(id)
                || findById(presets, activeId) == null) {
            int nextIndex = Math.min(index, presets.size() - 1);
            activeId = presets.get(nextIndex).id;
        }
        saveRecordsAndActive(context, kind, presets, activeId);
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
        ensureSeeded(context, kind);
        List<ImportPreset> incoming = parseImportJson(kind, rawJson);
        List<Preset> presets = loadRecords(context, kind);
        Set<String> usedNames = new HashSet<>();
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
        // Keep the previously active preset until the caller has successfully
        // applied the imported layout. Otherwise a failed apply would leave the
        // active id pointing at a layout that was never shown.
        saveRecordsAndActive(context, kind, presets, getActivePresetId(context, kind));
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
            VirtualControllerLayoutSnapshot.copyContainer(source, entry);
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

    private static void saveRecordsAndActive(Context context, Kind kind, List<Preset> presets,
                                             String activeId) {
        saveRecordsAndActive(context, kind, presets, activeId, false);
    }

    private static void saveRecordsAndActive(Context context, Kind kind, List<Preset> presets,
                                             String activeId, boolean seeded) {
        JSONArray array = new JSONArray();
        for (Preset preset : presets) {
            try {
                array.put(preset.toJson());
            } catch (JSONException ignored) {
            }
        }
        SharedPreferences.Editor editor = prefs(context).edit()
                .putString(recordsKey(kind), array.toString());
        if (activeId == null || activeId.isEmpty()) {
            editor.remove(activeKey(kind));
        } else {
            editor.putString(activeKey(kind), activeId);
        }
        if (seeded) editor.putBoolean(seededKey(kind), true);
        editor.apply();
    }

    private static Preset findById(List<Preset> presets, String id) {
        if (id == null || id.isEmpty()) return null;
        for (Preset preset : presets) {
            if (preset.id.equals(id)) return preset;
        }
        return null;
    }

    private static String newPresetId() {
        return "vp_" + UUID.randomUUID().toString().replace("-", "").substring(0, 12);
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
