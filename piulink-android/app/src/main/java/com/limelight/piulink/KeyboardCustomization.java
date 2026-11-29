package com.limelight.piulink;

import android.content.SharedPreferences;
import android.view.KeyEvent;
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
        int[] special = {113,114,57,58,59,60,117,118,115,61,66,62,111,67,112,122,123,92,93,19,20,21,22,
                124,68,69,70,71,72,73,74,75,76,55,56};
        for (int code : special) keys.add(code);
        for (int code = KeyEvent.KEYCODE_A; code <= KeyEvent.KEYCODE_Z; code++) keys.add(code);
        for (int code = KeyEvent.KEYCODE_0; code <= KeyEvent.KEYCODE_9; code++) keys.add(code);
        for (int code = KeyEvent.KEYCODE_F1; code <= KeyEvent.KEYCODE_F12; code++) keys.add(code);
        KEYS = Collections.unmodifiableList(keys);
    }

    private final SharedPreferences prefs;
    private final android.util.SparseIntArray targets = new android.util.SparseIntArray();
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
    public void setTarget(int source, int target) {
        SharedPreferences.Editor edit = prefs.edit();
        if (source == target) edit.remove("stream.key." + source);
        else edit.putInt("stream.key." + source, target);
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
        return KeyEvent.keyCodeToString(code).replace("KEYCODE_", "").replace("META_", "WIN_")
                .replace("FORWARD_DEL", "Delete").replaceAll("^DEL$", "Backspace")
                .replace("_LEFT", " (L)").replace("_RIGHT", " (R)").replace('_', ' ');
    }
    public static String label(ShortcutChord chord) {
        int mods = chord.getModifiers();
        return ((mods & 2) != 0 ? "Ctrl+" : "") + ((mods & 4) != 0 ? "Alt+" : "") +
                ((mods & 1) != 0 ? "Shift+" : "") + ((mods & 8) != 0 ? "Win+" : "") + label(chord.getKeyCode());
    }
}
