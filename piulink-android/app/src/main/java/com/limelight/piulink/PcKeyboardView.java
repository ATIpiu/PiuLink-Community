package com.limelight.piulink;

import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.Color;
import android.graphics.Typeface;
import android.util.AttributeSet;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.KeyEvent;
import android.widget.Button;
import android.widget.LinearLayout;

import com.limelight.R;
import com.limelight.nvstream.input.KeyboardPacket;

public final class PcKeyboardView extends LinearLayout {
    public interface Listener {
        void press(int code, byte modifiers);
    }

    // Android key names describe physical PC keys. Windows applies its active input layout.
    static final String[] ROWS = {
        "ESCAPE F1 F2 F3 F4 F5 F6 F7 F8 F9 F10 F11 F12 HIDE",
        "GRAVE 1 2 3 4 5 6 7 8 9 0 MINUS EQUALS DEL",
        "TAB Q W E R T Y U I O P LEFT_BRACKET RIGHT_BRACKET BACKSLASH",
        "CAPS_LOCK A S D F G H J K L SEMICOLON APOSTROPHE ENTER",
        "SHIFT_LEFT Z X C V B N M COMMA PERIOD SLASH DPAD_UP FORWARD_DEL",
        "CTRL_LEFT META_LEFT ALT_LEFT SPACE MOVE_HOME MOVE_END PAGE_UP PAGE_DOWN DPAD_LEFT DPAD_DOWN DPAD_RIGHT"
    };
    private byte modifiers;
    private boolean lockModifiers;

    public PcKeyboardView(Context context, AttributeSet attrs) {
        super(context, attrs);
    }

    public void bind(Listener listener, Runnable close) {
        android.content.SharedPreferences prefs = android.preference.PreferenceManager.getDefaultSharedPreferences(getContext());
        lockModifiers = prefs.getBoolean(StreamLayout.LOCK_MODS, false);
        int font = StreamLayout.KB_FONT.read(prefs);
        int margin = dp(StreamLayout.KB_GAP.read(prefs));
        int height = dp(StreamLayout.KB_KEY_HEIGHT.read(prefs));
        boolean functionRow = prefs.getBoolean(StreamLayout.FUNCTION_ROW, true);
        for (int i = functionRow ? 0 : 1; i < ROWS.length; i++) {
            String layout = ROWS[i];
            if (!functionRow && i == ROWS.length - 1) layout += " HIDE";
            LinearLayout row = new LinearLayout(getContext());
            addView(row, LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT);
            for (String name : layout.split(" ")) {
                boolean hide = name.equals("HIDE");
                int code = hide ? KeyEvent.KEYCODE_UNKNOWN : KeyEvent.keyCodeFromString("KEYCODE_" + name);
                Button key = new Button(getContext());
                key.setTag(name);
                key.setGravity(Gravity.CENTER);
                key.setAllCaps(false);
                key.setFocusable(false);
                key.setMinWidth(0);
                key.setMinimumWidth(0);
                key.setMaxLines(1);
                key.setPadding(dp(1), 0, dp(1), 0);
                key.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
                key.setLetterSpacing(0f);
                key.setTextColor(Color.WHITE);
                key.setTextSize(font);
                key.setBackgroundTintList(null);
                key.setBackgroundResource(R.drawable.bg_bottom_shortcut_key);
                if (android.os.Build.VERSION.SDK_INT >= 26)
                    key.setAutoSizeTextTypeUniformWithConfiguration(8, font, 1, TypedValue.COMPLEX_UNIT_SP);
                key.setContentDescription(hide ? getResources().getString(R.string.hide_pc_keyboard) : KeyboardCustomization.label(code));
                key.setOnClickListener(v -> {
                    if (hide) { close.run(); return; }
                    byte mod = KeyboardCustomization.modifier(code);
                    if (mod != 0) {
                        modifiers ^= mod;
                        refreshKeys();
                    } else {
                        listener.press(code, modifiers);
                        if (!lockModifiers) clearModifiers();
                    }
                });
                float weight = name.equals("SPACE") ? 3.5f : name.equals("ENTER") || name.equals("DEL") ? 1.6f : 1f;
                LayoutParams size = new LayoutParams(0, height, weight);
                size.setMargins(margin, margin, margin, margin);
                row.addView(key, size);
            }
        }
        refreshKeys();
    }

    public void clearModifiers() {
        if (modifiers != 0) {
            modifiers = 0;
            refreshKeys();
        }
    }

    private void refreshKeys() {
        boolean shift = (modifiers & KeyboardPacket.MODIFIER_SHIFT) != 0;
        for (int i = 0; i < getChildCount(); i++) {
            LinearLayout row = (LinearLayout) getChildAt(i);
            for (int j = 0; j < row.getChildCount(); j++) {
                Button key = (Button) row.getChildAt(j);
                String name = (String) key.getTag();
                byte mod = KeyboardCustomization.modifier(KeyEvent.keyCodeFromString("KEYCODE_" + name));
                boolean selected = (mod & modifiers) != 0;
                key.setSelected(selected);
                key.setBackgroundTintList(selected ? ColorStateList.valueOf(0xFFB5E7D8) : null);
                key.setTextColor(selected ? 0xFF142921 : Color.WHITE);
                key.setText(keyLabel(name, shift));
            }
        }
    }

    private String keyLabel(String name, boolean shift) {
        if (name.length() == 1 && Character.isDigit(name.charAt(0)) && shift)
            return String.valueOf(")!@#$%^&*(".charAt(name.charAt(0) - '0'));
        switch (name) {
            case "ESCAPE": return "Esc";
            case "HIDE": return "⌄";
            case "DEL": return "⌫";
            case "FORWARD_DEL": return "Del";
            case "CAPS_LOCK": return "Caps";
            case "SHIFT_LEFT": return "Shift";
            case "CTRL_LEFT": return "Ctrl";
            case "META_LEFT": return "Win";
            case "ALT_LEFT": return "Alt";
            case "ENTER": return "Enter";
            case "SPACE": return getResources().getString(R.string.pc_space_key);
            case "TAB": return "Tab";
            case "MOVE_HOME": return "Home";
            case "MOVE_END": return "End";
            case "PAGE_UP": return "PgUp";
            case "PAGE_DOWN": return "PgDn";
            case "DPAD_LEFT": return "←";
            case "DPAD_UP": return "↑";
            case "DPAD_DOWN": return "↓";
            case "DPAD_RIGHT": return "→";
            case "GRAVE": return shift ? "~" : "`";
            case "MINUS": return shift ? "_" : "-";
            case "EQUALS": return shift ? "+" : "=";
            case "LEFT_BRACKET": return shift ? "{" : "[";
            case "RIGHT_BRACKET": return shift ? "}" : "]";
            case "BACKSLASH": return shift ? "|" : "\\";
            case "SEMICOLON": return shift ? ":" : ";";
            case "APOSTROPHE": return shift ? "\"" : "'";
            case "COMMA": return shift ? "<" : ",";
            case "PERIOD": return shift ? ">" : ".";
            case "SLASH": return shift ? "?" : "/";
            default: return name;
        }
    }

    private int dp(int value) {
        return Math.round(getResources().getDisplayMetrics().density * value);
    }
}
