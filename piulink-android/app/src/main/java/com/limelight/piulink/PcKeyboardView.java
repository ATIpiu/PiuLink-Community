package com.limelight.piulink;

import android.content.Context;
import android.content.res.ColorStateList;
import android.content.res.Resources;
import android.graphics.drawable.InsetDrawable;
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
import com.limelight.utils.UiHelper;

public final class PcKeyboardView extends LinearLayout {
    public interface Listener {
        void press(int code, byte modifiers);
    }

    public interface ModifierListener {
        void onModifiersChanged(byte modifiers);
    }

    // Android key names describe physical PC keys. Windows applies its active input layout.
    static final String[] ROWS = {
        "ESCAPE F1 F2 F3 F4 F5 F6 F7 F8 F9 F10 F11 F12",
        "GRAVE 1 2 3 4 5 6 7 8 9 0 MINUS EQUALS DEL MOVE_HOME",
        "TAB Q W E R T Y U I O P LEFT_BRACKET RIGHT_BRACKET BACKSLASH PAGE_UP",
        "CAPS_LOCK A S D F G H J K L SEMICOLON APOSTROPHE ENTER PAGE_DOWN",
        "SHIFT_LEFT Z X C V B N M COMMA PERIOD SLASH SHIFT_RIGHT DPAD_UP MOVE_END",
        "CTRL_LEFT META_LEFT ALT_LEFT SPACE ALT_RIGHT FORWARD_DEL HIDE DPAD_LEFT DPAD_DOWN DPAD_RIGHT"
    };
    private byte modifiers;
    private boolean lockModifiers;
    private boolean darkTheme;
    private ModifierListener modifierListener;

    public PcKeyboardView(Context context, AttributeSet attrs) {
        super(context, attrs);
    }

    public void bind(Listener listener, Runnable close) {
        bind(listener, close, null);
    }

    public void bind(Listener listener, Runnable close, ModifierListener modifierListener) {
        byte preservedModifiers = this.modifiers;
        this.modifierListener = modifierListener;
        this.darkTheme = UiHelper.isDarkThemeResolved(getContext());
        setBackgroundResource(darkTheme
                ? R.drawable.bg_bottom_shortcut_bar_dark
                : R.drawable.bg_bottom_shortcut_bar);
        removeAllViews();
        this.modifiers = preservedModifiers;
        android.content.SharedPreferences prefs = android.preference.PreferenceManager.getDefaultSharedPreferences(getContext());
        lockModifiers = prefs.getBoolean(StreamLayout.LOCK_MODS, false);
        int font = StreamLayout.KB_FONT.read(prefs);
        int margin = dp(StreamLayout.KB_GAP.read(prefs));
        int height = dp(StreamLayout.KB_KEY_HEIGHT.read(prefs));
        boolean functionRow = prefs.getBoolean(StreamLayout.FUNCTION_ROW, true);
        int keyBgRes = darkTheme
                ? R.drawable.bg_bottom_shortcut_key_dark
                : R.drawable.bg_bottom_shortcut_key;
        int baseTextColor = darkTheme ? 0xFFE2E8F0 : 0xFF1E293B;
        for (int i = functionRow ? 0 : 1; i < ROWS.length; i++) {
            String layout = ROWS[i];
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
                key.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
                key.setLetterSpacing(0f);
                key.setTextColor(baseTextColor);
                key.setTextSize(font);
                key.setStateListAnimator(null);
                key.setElevation(0f);
                key.setBackgroundTintList(null);
                key.setBackground(new InsetDrawable(getContext().getDrawable(keyBgRes),
                        margin, 0, margin, 0));
                key.setPadding(margin + dp(1), 0, margin + dp(1), 0);
                if (android.os.Build.VERSION.SDK_INT >= 26)
                    key.setAutoSizeTextTypeUniformWithConfiguration(8, font, 1, TypedValue.COMPLEX_UNIT_SP);
                key.setContentDescription(hide ? getResources().getString(R.string.hide_pc_keyboard) : KeyboardCustomization.label(code));
                if (code == KeyEvent.KEYCODE_META_LEFT) {
                    if (android.os.Build.VERSION.SDK_INT >= 26)
                        key.setTooltipText(getResources().getText(R.string.pc_win_key_hint));
                    key.setOnLongClickListener(v -> {
                        // Long-press explicitly sends a standalone Win key tap (e.g. Start Menu)
                        // without accidentally firing when simply disarming a lit Win modifier.
                        byte chordMods = (byte) (modifiers & ~KeyboardPacket.MODIFIER_META);
                        if (!lockModifiers) {
                            setModifiersInternal((byte) 0, true);
                        } else if ((modifiers & KeyboardPacket.MODIFIER_META) != 0) {
                            setModifiersInternal(chordMods, true);
                        }
                        if (listener != null) listener.press(code, chordMods);
                        return true;
                    });
                }
                key.setOnClickListener(v -> {
                    if (hide) { if (close != null) close.run(); return; }
                    byte mod = KeyboardCustomization.modifier(code);
                    if (mod != 0) {
                        // All modifier keys (Ctrl, Alt, Shift, Win) arm on first tap and cleanly
                        // disarm on second tap without sending a bare keystroke to the remote host.
                        setModifiersInternal((byte) (modifiers ^ mod), true);
                    } else {
                        byte activeMods = modifiers;
                        if (!lockModifiers && modifiers != 0) {
                            setModifiersInternal((byte) 0, true);
                        }
                        if (listener != null) listener.press(code, activeMods);
                    }
                });
                LayoutParams size = new LayoutParams(0, height, keyUnits(name));
                size.setMargins(0, margin, 0, margin);
                row.addView(key, size);
            }
        }
        refreshKeys();
    }

    public byte getModifiers() {
        return modifiers;
    }

    public void setModifiers(byte next) {
        setModifiersInternal(next, false);
    }

    public void clearModifiers() {
        setModifiersInternal((byte) 0, true);
    }

    private void setModifiersInternal(byte next, boolean notify) {
        if (modifiers != next) {
            modifiers = next;
            refreshKeys();
            if (notify && modifierListener != null) {
                modifierListener.onModifiersChanged(modifiers);
            }
        }
    }

    private void refreshKeys() {
        boolean shift = (modifiers & KeyboardPacket.MODIFIER_SHIFT) != 0;
        int inactiveTextColor = darkTheme ? 0xFFE2E8F0 : 0xFF1E293B;
        for (int i = 0; i < getChildCount(); i++) {
            LinearLayout row = (LinearLayout) getChildAt(i);
            for (int j = 0; j < row.getChildCount(); j++) {
                Button key = (Button) row.getChildAt(j);
                String name = (String) key.getTag();
                byte mod = KeyboardCustomization.modifier(KeyEvent.keyCodeFromString("KEYCODE_" + name));
                boolean selected = (mod & modifiers) != 0;
                key.setSelected(selected);
                key.setBackgroundTintList(selected ? ColorStateList.valueOf(0xFF2563EB) : null);
                key.setTextColor(selected ? Color.WHITE : inactiveTextColor);
                key.setText(keyLabel(getResources(), name, shift));
            }
        }
    }

    // Each typing row totals 16 units, including the navigation column on the right.
    static float keyUnits(String name) {
        switch (name) {
            case "SPACE": return 6.25f;
            case "SHIFT_LEFT": case "ENTER": return 2.25f;
            case "DEL": return 2f;
            case "SHIFT_RIGHT": case "CAPS_LOCK": return 1.75f;
            case "TAB": case "BACKSLASH": return 1.5f;
            case "CTRL_LEFT": case "META_LEFT": case "ALT_LEFT": return 1.25f;
            default: return 1f;
        }
    }

    static String keyLabel(Resources resources, String name, boolean shift) {
        if (name.length() == 1 && Character.isDigit(name.charAt(0)) && shift)
            return String.valueOf(")!@#$%^&*(".charAt(name.charAt(0) - '0'));
        switch (name) {
            case "ESCAPE": return "Esc";
            case "HIDE": return "⌄";
            case "DEL": return "⌫";
            case "FORWARD_DEL": return "Del";
            case "CAPS_LOCK": return "Caps";
            case "SHIFT_LEFT": case "SHIFT_RIGHT": return "Shift";
            case "CTRL_LEFT": return "Ctrl";
            case "META_LEFT": return "Win";
            case "ALT_LEFT": case "ALT_RIGHT": return "Alt";
            case "ENTER": return "Enter";
            case "SPACE": return resources.getString(R.string.pc_space_key);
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
