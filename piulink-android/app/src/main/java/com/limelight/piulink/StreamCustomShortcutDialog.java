package com.limelight.piulink;

import android.app.AlertDialog;
import android.content.Context;
import android.view.KeyEvent;
import android.widget.ArrayAdapter;
import android.widget.CheckBox;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.Spinner;
import android.widget.TextView;

import com.limelight.nvstream.input.KeyboardPacket;

import java.util.ArrayList;
import java.util.List;

/**
 * Dialog allowing users to create a custom keyboard shortcut chord for the bottom shortcut bar.
 */
public final class StreamCustomShortcutDialog {
    public interface Callback {
        void onAdded(String label, int keyCode, byte modifiers);
    }

    private static final int[] COMMON_KEYS = {
            KeyEvent.KEYCODE_A, KeyEvent.KEYCODE_B, KeyEvent.KEYCODE_C, KeyEvent.KEYCODE_D,
            KeyEvent.KEYCODE_E, KeyEvent.KEYCODE_F, KeyEvent.KEYCODE_G, KeyEvent.KEYCODE_H,
            KeyEvent.KEYCODE_I, KeyEvent.KEYCODE_J, KeyEvent.KEYCODE_K, KeyEvent.KEYCODE_L,
            KeyEvent.KEYCODE_M, KeyEvent.KEYCODE_N, KeyEvent.KEYCODE_O, KeyEvent.KEYCODE_P,
            KeyEvent.KEYCODE_Q, KeyEvent.KEYCODE_R, KeyEvent.KEYCODE_S, KeyEvent.KEYCODE_T,
            KeyEvent.KEYCODE_U, KeyEvent.KEYCODE_V, KeyEvent.KEYCODE_W, KeyEvent.KEYCODE_X,
            KeyEvent.KEYCODE_Y, KeyEvent.KEYCODE_Z,
            KeyEvent.KEYCODE_0, KeyEvent.KEYCODE_1, KeyEvent.KEYCODE_2, KeyEvent.KEYCODE_3,
            KeyEvent.KEYCODE_4, KeyEvent.KEYCODE_5, KeyEvent.KEYCODE_6, KeyEvent.KEYCODE_7,
            KeyEvent.KEYCODE_8, KeyEvent.KEYCODE_9,
            KeyEvent.KEYCODE_ESCAPE, KeyEvent.KEYCODE_TAB, KeyEvent.KEYCODE_CAPS_LOCK, KeyEvent.KEYCODE_ENTER,
            KeyEvent.KEYCODE_SPACE, KeyEvent.KEYCODE_DEL, KeyEvent.KEYCODE_FORWARD_DEL,
            KeyEvent.KEYCODE_MOVE_HOME, KeyEvent.KEYCODE_MOVE_END,
            KeyEvent.KEYCODE_PAGE_UP, KeyEvent.KEYCODE_PAGE_DOWN,
            KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_DPAD_DOWN,
            KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_DPAD_RIGHT,
            KeyEvent.KEYCODE_F1, KeyEvent.KEYCODE_F2, KeyEvent.KEYCODE_F3, KeyEvent.KEYCODE_F4,
            KeyEvent.KEYCODE_F5, KeyEvent.KEYCODE_F6, KeyEvent.KEYCODE_F7, KeyEvent.KEYCODE_F8,
            KeyEvent.KEYCODE_F9, KeyEvent.KEYCODE_F10, KeyEvent.KEYCODE_F11, KeyEvent.KEYCODE_F12,
            KeyEvent.KEYCODE_SYSRQ, KeyEvent.KEYCODE_INSERT
    };

    private StreamCustomShortcutDialog() {}

    public static void show(Context context, Callback callback) {
        int pad = Math.round(context.getResources().getDisplayMetrics().density * 16);
        LinearLayout root = new LinearLayout(context);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(pad, pad / 2, pad, pad / 2);

        TextView modTitle = new TextView(context);
        modTitle.setText("组合修饰键（可多选）");
        root.addView(modTitle);

        LinearLayout modRow = new LinearLayout(context);
        modRow.setOrientation(LinearLayout.HORIZONTAL);
        CheckBox cbCtrl = new CheckBox(context); cbCtrl.setText("Ctrl");
        CheckBox cbAlt = new CheckBox(context); cbAlt.setText("Alt");
        CheckBox cbShift = new CheckBox(context); cbShift.setText("Shift");
        CheckBox cbWin = new CheckBox(context); cbWin.setText("Win");
        modRow.addView(cbCtrl);
        modRow.addView(cbAlt);
        modRow.addView(cbShift);
        modRow.addView(cbWin);
        root.addView(modRow);

        TextView keyTitle = new TextView(context);
        keyTitle.setText("主按键");
        keyTitle.setPadding(0, pad / 2, 0, pad / 4);
        root.addView(keyTitle);

        List<String> keyLabels = new ArrayList<>();
        for (int code : COMMON_KEYS) {
            keyLabels.add(KeyboardCustomization.label(code));
        }
        Spinner keySpinner = new Spinner(context);
        ArrayAdapter<String> adapter = new ArrayAdapter<>(context, android.R.layout.simple_spinner_dropdown_item, keyLabels);
        keySpinner.setAdapter(adapter);
        root.addView(keySpinner);

        TextView labelTitle = new TextView(context);
        labelTitle.setText("按钮名称（留空则自动使用组合键名）");
        labelTitle.setPadding(0, pad / 2, 0, pad / 4);
        root.addView(labelTitle);

        EditText labelInput = new EditText(context);
        labelInput.setHint("例如：截屏 / 刷新 / 锁定");
        labelInput.setSingleLine(true);
        root.addView(labelInput);

        new AlertDialog.Builder(context)
                .setTitle("添加自定义快捷键")
                .setView(root)
                .setNegativeButton("取消", null)
                .setPositiveButton("添加", (dialog, which) -> {
                    byte mods = 0;
                    if (cbCtrl.isChecked()) mods |= KeyboardPacket.MODIFIER_CTRL;
                    if (cbAlt.isChecked()) mods |= KeyboardPacket.MODIFIER_ALT;
                    if (cbShift.isChecked()) mods |= KeyboardPacket.MODIFIER_SHIFT;
                    if (cbWin.isChecked()) mods |= KeyboardPacket.MODIFIER_META;
                    int idx = Math.max(0, Math.min(COMMON_KEYS.length - 1, keySpinner.getSelectedItemPosition()));
                    int keyCode = COMMON_KEYS[idx];
                    String label = labelInput.getText() == null ? "" : labelInput.getText().toString().trim();
                    callback.onAdded(label, keyCode, mods);
                })
                .show();
    }
}
