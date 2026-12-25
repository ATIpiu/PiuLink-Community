package com.limelight.piulink;

import android.content.Context;
import android.content.SharedPreferences;
import android.view.KeyEvent;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.input.KeyboardTranslator;
import com.limelight.nvstream.input.KeyboardPacket;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

public final class KeyboardCustomization {
    public static final String[] ACTIONS = {"copy","paste","window_next","next_tab","close_window","undo",
            "select_all","cut","find","save","escape","window_previous","task_view","show_desktop","task_manager"};
    public static final List<Integer> KEYS;
    static {
        ArrayList<Integer> keys = new ArrayList<>();
        int last = Math.max(KeyEvent.getMaxKeyCode(), KeyEvent.KEYCODE_F24);
        for (int code = 1; code <= last; code++) {
            if (KeyboardTranslator.translateKeyCode(code) != 0) keys.add(code);
        }
        KEYS = Collections.unmodifiableList(keys);
    }

    private final SharedPreferences prefs;
    private final android.util.SparseIntArray targets = new android.util.SparseIntArray();
    private boolean corruptShortcutsResetPending;
    public KeyboardCustomization(SharedPreferences prefs) {
        this.prefs = prefs;
        for (int source : KEYS) {
            int target = prefs.getInt("stream.key." + source, source);
            if (source != target && KEYS.contains(target)) targets.put(source, target);
        }
    }

    public List<String> shortcutOrder() {
        List<String> known = java.util.Arrays.asList(ACTIONS);
        List<String> ordered = new ArrayList<>();
        for (String id : prefs.getString("stream.shortcut.order", "").split(","))
            if (known.contains(id) && !ordered.contains(id)) ordered.add(id);
        for (String id : known) if (!ordered.contains(id)) ordered.add(id);
        return ordered;
    }

    public void moveShortcut(String action, int index) {
        List<String> order = shortcutOrder();
        if (!order.remove(action) || index < 0 || index > order.size()) return;
        order.add(index, action);
        prefs.edit().putString("stream.shortcut.order", android.text.TextUtils.join(",", order)).apply();
    }

    public int target(int source) { return targets.get(source, source); }
    public List<Integer> mappedKeys() {
        List<Integer> keys = new ArrayList<>();
        for (int i = 0; i < targets.size(); i++) keys.add(targets.keyAt(i));
        return keys;
    }

    public void saveMapping(int original, int source, int target) {
        SharedPreferences.Editor edit = prefs.edit();
        if (original != KeyEvent.KEYCODE_UNKNOWN && original != source) {
            targets.delete(original);
            edit.remove("stream.key." + original);
        }
        if (source == target) {
            targets.delete(source);
            edit.remove("stream.key." + source);
        } else {
            targets.put(source, target);
            edit.putInt("stream.key." + source, target);
        }
        edit.apply();
    }

    public ShortcutChord chord(String action) {
        ShortcutChord fallback = ShortcutChord.forAction(action);
        int value = prefs.getInt("stream.chord." + action, -1);
        if (value < 0 || fallback == null) return fallback;
        int code = value >>> 4;
        return KEYS.contains(code) && modifier(code) == 0 ? new ShortcutChord(code, (byte)(value & 15)) : fallback;
    }
    public void setChord(String action, int code, byte mods) {
        ShortcutChord fallback = ShortcutChord.forAction(action);
        SharedPreferences.Editor edit = prefs.edit();
        if (fallback.getKeyCode() == code && fallback.getModifiers() == mods) edit.remove("stream.chord." + action);
        else edit.putInt("stream.chord." + action, (code << 4) | mods);
        edit.apply();
    }
    public static byte modifier(int key) {
        switch (key) {
            case KeyEvent.KEYCODE_CTRL_LEFT: case KeyEvent.KEYCODE_CTRL_RIGHT: return KeyboardPacket.MODIFIER_CTRL;
            case KeyEvent.KEYCODE_ALT_LEFT: case KeyEvent.KEYCODE_ALT_RIGHT: return KeyboardPacket.MODIFIER_ALT;
            case KeyEvent.KEYCODE_META_LEFT: case KeyEvent.KEYCODE_META_RIGHT: return KeyboardPacket.MODIFIER_META;
            case KeyEvent.KEYCODE_SHIFT_LEFT: case KeyEvent.KEYCODE_SHIFT_RIGHT: return KeyboardPacket.MODIFIER_SHIFT;
            default: return 0;
        }
    }

    public static String label(int code) {
        if (code >= KeyEvent.KEYCODE_F13 && code <= KeyEvent.KEYCODE_F24) {
            return "F" + (13 + code - KeyEvent.KEYCODE_F13);
        }
        if (code == KeyEvent.KEYCODE_CAPS_LOCK) return "Caps Lock";
        if (code == KeyEvent.KEYCODE_SYSRQ) return "Print Screen";
        if (code == KeyEvent.KEYCODE_BREAK) return "Pause";
        if (code == KeyEvent.KEYCODE_NUMPAD_ENTER) return "Numpad Enter (Enter)";
        if (code == KeyEvent.KEYCODE_NUMPAD_EQUALS) return "Numpad = (=)";
        return KeyEvent.keyCodeToString(code).replace("KEYCODE_", "").replace("META_", "WIN_")
                .replace("FORWARD_DEL", "Delete").replaceAll("^DEL$", "Backspace")
                .replace("_LEFT", " (L)").replace("_RIGHT", " (R)").replace('_', ' ');
    }
    public static final String PREF_CUSTOM_SHORTCUTS = "stream.shortcut.custom";

    public static final class CustomShortcut {
        public final String id;
        public final String label;
        public final int keyCode;
        public final byte modifiers;

        public CustomShortcut(String id, String label, int keyCode, byte modifiers) {
            this.id = id;
            this.label = label == null ? "" : label.trim();
            this.keyCode = keyCode;
            this.modifiers = (byte) (modifiers & 0x0F);
        }

        public String displayLabel() {
            if (!label.isEmpty()) return label;
            return KeyboardCustomization.label(new ShortcutChord(keyCode, modifiers))
                    .replace("ESCAPE", "Esc")
                    .replace("TAB", "Tab");
        }
    }

    public List<CustomShortcut> customShortcuts() {
        List<CustomShortcut> list = new ArrayList<>();
        String raw = prefs.getString(PREF_CUSTOM_SHORTCUTS, "");
        if (raw == null || raw.isEmpty()) return list;
        try {
            org.json.JSONArray arr = new org.json.JSONArray(raw);
            for (int i = 0; i < arr.length(); i++) {
                org.json.JSONObject obj = arr.optJSONObject(i);
                if (obj == null) continue;
                int code = obj.optInt("keyCode", 0);
                if (code <= 0 || !KEYS.contains(code)) continue;
                String id = obj.optString("id", "c" + i);
                String label = obj.optString("label", "");
                byte mods = (byte) (obj.optInt("modifiers", 0) & 0x0F);
                list.add(new CustomShortcut(id, label, code, mods));
            }
        } catch (org.json.JSONException e) {
            LimeLog.warning("KeyboardCustomization: corrupt custom shortcuts JSON, resetting: " + e.getMessage());
            prefs.edit()
                    .putString(PREF_CUSTOM_SHORTCUTS + ".corrupt", raw)
                    .remove(PREF_CUSTOM_SHORTCUTS)
                    .apply();
            corruptShortcutsResetPending = true;
        }
        return list;
    }

    public boolean consumeCorruptShortcutsNotice() {
        boolean pending = corruptShortcutsResetPending;
        corruptShortcutsResetPending = false;
        return pending;
    }

    public void showCorruptNoticeIfNeeded(Context context) {
        if (context != null && consumeCorruptShortcutsNotice()) {
            android.widget.Toast.makeText(
                    context.getApplicationContext(),
                    R.string.keyboard_custom_shortcuts_corrupt,
                    android.widget.Toast.LENGTH_LONG).show();
        }
    }

    public void addCustomShortcut(String label, int keyCode, byte modifiers) {
        List<CustomShortcut> list = customShortcuts();
        String id = "c_" + Long.toHexString(System.currentTimeMillis());
        list.add(new CustomShortcut(id, label, keyCode, modifiers));
        saveCustomShortcuts(list);
    }

    public void removeCustomShortcut(String id) {
        List<CustomShortcut> list = customShortcuts();
        boolean changed = false;
        for (int i = list.size() - 1; i >= 0; i--) {
            if (list.get(i).id.equals(id)) {
                list.remove(i);
                changed = true;
            }
        }
        if (changed) saveCustomShortcuts(list);
    }

    private void saveCustomShortcuts(List<CustomShortcut> list) {
        org.json.JSONArray arr = new org.json.JSONArray();
        for (CustomShortcut item : list) {
            try {
                org.json.JSONObject obj = new org.json.JSONObject();
                obj.put("id", item.id);
                obj.put("label", item.label);
                obj.put("keyCode", item.keyCode);
                obj.put("modifiers", item.modifiers & 0x0F);
                arr.put(obj);
            } catch (org.json.JSONException e) {
                LimeLog.warning("KeyboardCustomization.saveCustomShortcuts skipped item "
                        + item.id + ": " + e.getMessage());
            }
        }
        prefs.edit().putString(PREF_CUSTOM_SHORTCUTS, arr.toString()).apply();
    }

    public static String label(ShortcutChord chord) {
        int mods = chord.getModifiers();
        return ((mods & 2) != 0 ? "Ctrl+" : "") + ((mods & 4) != 0 ? "Alt+" : "") +
                ((mods & 1) != 0 ? "Shift+" : "") + ((mods & 8) != 0 ? "Win+" : "") + label(chord.getKeyCode());
    }
}
