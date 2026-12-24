package com.limelight.piulink;

import android.app.AlertDialog;
import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.preference.PreferenceManager;
import android.text.InputType;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ArrayAdapter;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.EditText;
import android.widget.HorizontalScrollView;
import android.widget.ImageButton;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;

import androidx.core.content.ContextCompat;

import com.limelight.R;
import com.limelight.nvstream.input.KeyboardPacket;
import com.limelight.utils.FluidMotion;
import com.limelight.utils.TouchDialog;

import java.util.ArrayList;
import java.util.List;

/** Interactive editor for the customizable right-side stream dock buttons. */
public final class StreamRightDockEditor {
    private StreamRightDockEditor() {}

    private static boolean isContextAlive(Context context) {
        if (context == null) return false;
        if (context instanceof android.app.Activity) {
            android.app.Activity a = (android.app.Activity) context;
            return !a.isFinishing() && !a.isDestroyed();
        }
        return true;
    }

    public static void show(Context context, Runnable onChanged) {
        if (!isContextAlive(context)) return;
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        boolean zh = StreamRightDockConfig.isChinese(context);
        List<StreamRightDockConfig.Item> working = new ArrayList<>();
        for (StreamRightDockConfig.Item item : StreamRightDockConfig.load(prefs)) {
            working.add(item.copy());
        }
        if (StreamRightDockConfig.consumeLoadCorrupted()) {
            Toast.makeText(context, R.string.right_dock_config_corrupt, Toast.LENGTH_LONG).show();
        }

        LinearLayout root = new LinearLayout(context);
        root.setOrientation(LinearLayout.VERTICAL);
        int pad = dp(context, 16);
        root.setPadding(pad, dp(context, 8), pad, dp(context, 8));

        TextView hint = new TextView(context);
        hint.setText(zh
                ? "自定义流页面右侧按钮的数量与顺序。每个按钮可以是内置功能键，也可以是带自定义图标的快捷键。"
                : "Customize the buttons on the right edge of the stream. Each slot can be a built-in action or a shortcut with your chosen icon.");
        hint.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        hint.setTextColor(ContextCompat.getColor(context, R.color.piulink_text_secondary));
        LinearLayout.LayoutParams hintLp = new LinearLayout.LayoutParams(-1, -2);
        hintLp.bottomMargin = dp(context, 10);
        root.addView(hint, hintLp);

        CheckBox showDockToggle = new CheckBox(context);
        showDockToggle.setChecked(StreamLayout.rightDockEnabled(prefs));
        showDockToggle.setText(zh ? "显示右侧悬浮按钮（含屏幕键盘）" : "Show right-side buttons (incl. keyboard)");
        showDockToggle.setTextColor(ContextCompat.getColor(context, R.color.piulink_text_primary));
        LinearLayout.LayoutParams toggleLp = new LinearLayout.LayoutParams(-1, -2);
        toggleLp.bottomMargin = dp(context, 10);
        root.addView(showDockToggle, toggleLp);

        LinearLayout listContainer = new LinearLayout(context);
        listContainer.setOrientation(LinearLayout.VERTICAL);
        root.addView(listContainer, new LinearLayout.LayoutParams(-1, -2));

        LinearLayout addRow = new LinearLayout(context);
        addRow.setOrientation(LinearLayout.HORIZONTAL);
        LinearLayout.LayoutParams addRowLp = new LinearLayout.LayoutParams(-1, -2);
        addRowLp.topMargin = dp(context, 10);
        root.addView(addRow, addRowLp);

        Runnable[] rebuildRef = new Runnable[1];
        rebuildRef[0] = () -> {
            listContainer.removeAllViews();
            int accent = ContextCompat.getColor(context, R.color.piulink_text_primary);
            int secondary = ContextCompat.getColor(context, R.color.piulink_text_secondary);
            for (int i = 0; i < working.size(); i++) {
                final int index = i;
                StreamRightDockConfig.Item item = working.get(i);

                LinearLayout row = new LinearLayout(context);
                row.setOrientation(LinearLayout.HORIZONTAL);
                row.setGravity(Gravity.CENTER_VERTICAL);
                row.setPadding(dp(context, 10), dp(context, 8), dp(context, 6), dp(context, 8));
                GradientDrawable bg = new GradientDrawable();
                bg.setCornerRadius(dp(context, 12));
                bg.setColor(ContextCompat.getColor(context, R.color.piulink_surface_secondary));
                bg.setStroke(Math.max(1, dp(context, 1)), ContextCompat.getColor(context, R.color.airbuddy_input_rim));
                row.setBackground(bg);

                ImageView iconView = new ImageView(context);
                iconView.setImageDrawable(StreamRightDockConfig.createIconDrawable(context, item.icon, accent));
                iconView.setScaleType(ImageView.ScaleType.FIT_CENTER);
                LinearLayout.LayoutParams iconLp = new LinearLayout.LayoutParams(dp(context, 26), dp(context, 26));
                iconLp.setMarginEnd(dp(context, 10));
                row.addView(iconView, iconLp);

                LinearLayout textCol = new LinearLayout(context);
                textCol.setOrientation(LinearLayout.VERTICAL);
                TextView title = new TextView(context);
                title.setText(item.displayLabel(context));
                title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14.5f);
                title.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
                title.setTextColor(accent);
                TextView sub = new TextView(context);
                sub.setText(item.subtitle(context));
                sub.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
                sub.setTextColor(secondary);
                textCol.addView(title);
                textCol.addView(sub);
                row.addView(textCol, new LinearLayout.LayoutParams(0, -2, 1f));

                row.setOnClickListener(v -> showItemEditor(context, item, edited -> {
                    working.set(index, edited);
                    rebuildRef[0].run();
                }));

                row.addView(smallActionButton(context, "↑", index > 0, v -> {
                    if (index > 0) {
                        StreamRightDockConfig.Item moved = working.remove(index);
                        working.add(index - 1, moved);
                        rebuildRef[0].run();
                    }
                }));
                row.addView(smallActionButton(context, "↓", index < working.size() - 1, v -> {
                    if (index < working.size() - 1) {
                        StreamRightDockConfig.Item moved = working.remove(index);
                        working.add(index + 1, moved);
                        rebuildRef[0].run();
                    }
                }));
                row.addView(smallActionButton(context, "✕", working.size() > 1, v -> {
                    if (working.size() > 1) {
                        working.remove(index);
                        rebuildRef[0].run();
                    }
                }));

                LinearLayout.LayoutParams rowLp = new LinearLayout.LayoutParams(-1, -2);
                rowLp.bottomMargin = dp(context, 7);
                listContainer.addView(row, rowLp);
            }
        };

        Button addFn = pillButton(context, zh ? "+ 功能键" : "+ Action", v -> {
            if (working.size() >= StreamRightDockConfig.MAX_ITEMS) {
                Toast.makeText(context, R.string.right_dock_max_items, Toast.LENGTH_SHORT).show();
                return;
            }
            StreamRightDockConfig.Item draft = StreamRightDockConfig.Item.function(StreamRightDockConfig.FN_SHOW_DESKTOP);
            showItemEditor(context, draft, created -> {
                working.add(created);
                rebuildRef[0].run();
            });
        });
        Button addKey = pillButton(context, zh ? "+ 快捷键" : "+ Shortcut", v -> {
            if (working.size() >= StreamRightDockConfig.MAX_ITEMS) {
                Toast.makeText(context, R.string.right_dock_max_items, Toast.LENGTH_SHORT).show();
                return;
            }
            StreamRightDockConfig.Item draft = StreamRightDockConfig.Item.shortcut(
                    KeyEvent.KEYCODE_C, KeyboardPacket.MODIFIER_CTRL, "copy", "");
            showItemEditor(context, draft, created -> {
                working.add(created);
                rebuildRef[0].run();
            });
        });
        LinearLayout.LayoutParams b1 = new LinearLayout.LayoutParams(0, -2, 1f);
        b1.setMarginEnd(dp(context, 6));
        LinearLayout.LayoutParams b2 = new LinearLayout.LayoutParams(0, -2, 1f);
        b2.setMarginStart(dp(context, 6));
        addRow.addView(addFn, b1);
        addRow.addView(addKey, b2);

        rebuildRef[0].run();

        ScrollView scroll = new ScrollView(context);
        scroll.addView(root);
        if (!isContextAlive(context)) return;
        new TouchDialog(context)
                .setTitle(zh ? "右侧按钮自定义" : "Customize right buttons")
                .setView(scroll)
                .setNegativeButton(android.R.string.cancel, null)
                .setNeutralButton(zh ? "恢复默认" : "Reset", (d, w) -> {
                    prefs.edit().putBoolean(StreamLayout.RIGHT_DOCK, true).apply();
                    StreamRightDockConfig.save(prefs, StreamRightDockConfig.defaults());
                    if (isContextAlive(context) && onChanged != null) onChanged.run();
                })
                .setPositiveButton(android.R.string.ok, (d, w) -> {
                    boolean showDock = showDockToggle.isChecked();
                    SharedPreferences.Editor editor = prefs.edit().putBoolean(StreamLayout.RIGHT_DOCK, showDock);
                    if (!showDock && StreamLayout.leftHandleHidden(prefs)) {
                        editor.putBoolean(StreamLayout.LEFT_HANDLE_HIDDEN, false);
                        if (isContextAlive(context)) {
                            Toast.makeText(context, R.string.right_dock_restored_left_handle, Toast.LENGTH_SHORT).show();
                        }
                    }
                    editor.apply();
                    StreamRightDockConfig.save(prefs, working);
                    if (isContextAlive(context) && onChanged != null) onChanged.run();
                })
                .show();
    }

    private interface ItemCallback {
        void onSave(StreamRightDockConfig.Item item);
    }

    private static void showItemEditor(Context context, StreamRightDockConfig.Item original, ItemCallback callback) {
        if (!isContextAlive(context)) return;
        boolean zh = StreamRightDockConfig.isChinese(context);
        StreamRightDockConfig.Item draft = original.copy();

        LinearLayout form = new LinearLayout(context);
        form.setOrientation(LinearLayout.VERTICAL);
        int pad = dp(context, 16);
        form.setPadding(pad, dp(context, 8), pad, dp(context, 8));

        // Type switch: Function vs Shortcut
        LinearLayout typeRow = new LinearLayout(context);
        typeRow.setOrientation(LinearLayout.HORIZONTAL);
        Button fnTab = new Button(context);
        Button keyTab = new Button(context);
        styleTab(context, fnTab, zh ? "功能键" : "Action");
        styleTab(context, keyTab, zh ? "快捷键" : "Shortcut");
        LinearLayout.LayoutParams t1 = new LinearLayout.LayoutParams(0, dp(context, 40), 1f);
        t1.setMarginEnd(dp(context, 6));
        LinearLayout.LayoutParams t2 = new LinearLayout.LayoutParams(0, dp(context, 40), 1f);
        t2.setMarginStart(dp(context, 6));
        typeRow.addView(fnTab, t1);
        typeRow.addView(keyTab, t2);
        form.addView(typeRow);

        // Function section
        LinearLayout fnSection = new LinearLayout(context);
        fnSection.setOrientation(LinearLayout.VERTICAL);
        form.addView(fnSection);

        ArrayList<String> fnLabels = new ArrayList<>();
        int initialFn = 0;
        for (int i = 0; i < StreamRightDockConfig.FUNCTIONS.size(); i++) {
            StreamRightDockConfig.FunctionSpec spec = StreamRightDockConfig.FUNCTIONS.get(i);
            fnLabels.add(spec.label(context) + " · " + spec.subtitle(context));
            if (spec.id.equals(draft.action)) initialFn = i;
        }
        int[] selectedFn = {initialFn};
        Button fnSelector = selectorButton(context, fnSection, zh ? "选择功能" : "Select action", fnLabels, selectedFn, null);

        // Shortcut section
        LinearLayout keySection = new LinearLayout(context);
        keySection.setOrientation(LinearLayout.VERTICAL);
        form.addView(keySection);

        // Quick shortcut presets
        TextView presetTitle = sectionLabel(context, zh ? "常用预设（一键填入）" : "Presets (one tap)");
        keySection.addView(presetTitle);
        HorizontalScrollView presetScroll = new HorizontalScrollView(context);
        presetScroll.setHorizontalScrollBarEnabled(false);
        LinearLayout presetRow = new LinearLayout(context);
        presetRow.setOrientation(LinearLayout.HORIZONTAL);
        presetScroll.addView(presetRow);
        LinearLayout.LayoutParams psLp = new LinearLayout.LayoutParams(-1, -2);
        psLp.topMargin = dp(context, 6);
        keySection.addView(presetScroll, psLp);

        // Modifiers
        TextView modTitle = sectionLabel(context, "Ctrl / Alt / Shift / Win");
        keySection.addView(modTitle);
        LinearLayout modRow = new LinearLayout(context);
        modRow.setOrientation(LinearLayout.HORIZONTAL);
        LinearLayout.LayoutParams mLp = new LinearLayout.LayoutParams(-1, -2);
        mLp.topMargin = dp(context, 6);
        keySection.addView(modRow, mLp);
        CheckBox[] modBoxes = new CheckBox[4];
        String[] modNames = {"Ctrl", "Alt", "Shift", "Win"};
        byte[] modMasks = {
                KeyboardPacket.MODIFIER_CTRL,
                KeyboardPacket.MODIFIER_ALT,
                KeyboardPacket.MODIFIER_SHIFT,
                KeyboardPacket.MODIFIER_META
        };
        Runnable refreshMods = () -> {
            int blue = ContextCompat.getColor(context, R.color.piulink_blue);
            int onAccent = ContextCompat.getColor(context, R.color.piulink_on_accent);
            int surface = ContextCompat.getColor(context, R.color.piulink_surface_secondary);
            int rim = ContextCompat.getColor(context, R.color.airbuddy_input_rim);
            int primary = ContextCompat.getColor(context, R.color.piulink_text_primary);
            for (CheckBox box : modBoxes) {
                if (box == null) continue;
                boolean checked = box.isChecked();
                GradientDrawable bg = new GradientDrawable();
                bg.setCornerRadius(dp(context, 10));
                if (checked) {
                    bg.setColor(blue);
                    box.setTextColor(onAccent);
                } else {
                    bg.setColor(surface);
                    bg.setStroke(Math.max(1, dp(context, 1)), rim);
                    box.setTextColor(primary);
                }
                box.setBackground(bg);
            }
        };
        for (int i = 0; i < 4; i++) {
            CheckBox pill = new CheckBox(context);
            pill.setText(modNames[i]);
            pill.setButtonDrawable(null);
            pill.setGravity(Gravity.CENTER);
            pill.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f);
            pill.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
            pill.setMinHeight(dp(context, 38));
            pill.setChecked((draft.modifiers & modMasks[i]) != 0);
            pill.setOnCheckedChangeListener((b, checked) -> refreshMods.run());
            FluidMotion.installPressSpring(pill);
            modBoxes[i] = pill;
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(0, -2, 1f);
            if (i > 0) lp.setMarginStart(dp(context, 6));
            modRow.addView(pill, lp);
        }
        refreshMods.run();

        // Target key selector
        ArrayList<Integer> keyCodes = new ArrayList<>(KeyboardCustomization.KEYS);
        keyCodes.removeIf(code -> KeyboardCustomization.modifier(code) != 0);
        ArrayList<String> keyLabels = new ArrayList<>();
        for (int code : keyCodes) keyLabels.add(KeyboardCustomization.label(code));
        int[] selectedKey = {Math.max(0, keyCodes.indexOf(draft.keyCode))};
        Button keySelector = selectorButton(context, keySection, zh ? "选择按键" : "Target key", keyLabels, selectedKey, null);

        // Label override
        TextView nameLabel = sectionLabel(context, zh ? "显示名称（可选）" : "Custom label (optional)");
        form.addView(nameLabel);
        EditText nameInput = new EditText(context);
        nameInput.setSingleLine(true);
        nameInput.setInputType(InputType.TYPE_CLASS_TEXT);
        nameInput.setText(draft.label);
        nameInput.setHint(zh ? "留空则使用默认名称" : "Leave empty for default");
        nameInput.setTextColor(ContextCompat.getColor(context, R.color.piulink_text_primary));
        nameInput.setHintTextColor(ContextCompat.getColor(context, R.color.piulink_text_secondary));
        nameInput.setBackgroundResource(R.drawable.bg_text_field);
        nameInput.setPadding(dp(context, 14), dp(context, 10), dp(context, 14), dp(context, 10));
        LinearLayout.LayoutParams nLp = new LinearLayout.LayoutParams(-1, -2);
        nLp.topMargin = dp(context, 6);
        form.addView(nameInput, nLp);

        // Icon / Logo picker grid
        TextView iconTitle = sectionLabel(context, zh ? "选择图标 / Logo" : "Choose icon / logo");
        form.addView(iconTitle);
        String[] selectedIcon = {draft.icon};
        LinearLayout iconGrid = new LinearLayout(context);
        iconGrid.setOrientation(LinearLayout.VERTICAL);
        LinearLayout.LayoutParams igLp = new LinearLayout.LayoutParams(-1, -2);
        igLp.topMargin = dp(context, 6);
        form.addView(iconGrid, igLp);

        List<ImageButton> iconButtons = new ArrayList<>();
        Runnable refreshIcons = () -> {
            int blue = ContextCompat.getColor(context, R.color.piulink_blue);
            int surface = ContextCompat.getColor(context, R.color.piulink_surface_secondary);
            int rim = ContextCompat.getColor(context, R.color.airbuddy_input_rim);
            int primary = ContextCompat.getColor(context, R.color.piulink_text_primary);
            int onAccent = ContextCompat.getColor(context, R.color.piulink_on_accent);
            for (int i = 0; i < iconButtons.size(); i++) {
                String icon = StreamRightDockConfig.ICONS.get(i);
                boolean active = icon.equals(selectedIcon[0]);
                ImageButton btn = iconButtons.get(i);
                GradientDrawable bg = new GradientDrawable();
                bg.setCornerRadius(dp(context, 10));
                bg.setColor(active ? blue : surface);
                bg.setStroke(Math.max(1, dp(context, active ? 2 : 1)), active ? blue : rim);
                btn.setBackground(bg);
                btn.setImageDrawable(StreamRightDockConfig.createIconDrawable(context, icon, active ? onAccent : primary));
            }
        };

        int cols = 5;
        LinearLayout currentRow = null;
        for (int i = 0; i < StreamRightDockConfig.ICONS.size(); i++) {
            if (i % cols == 0) {
                currentRow = new LinearLayout(context);
                currentRow.setOrientation(LinearLayout.HORIZONTAL);
                LinearLayout.LayoutParams rLp = new LinearLayout.LayoutParams(-1, -2);
                if (i > 0) rLp.topMargin = dp(context, 6);
                iconGrid.addView(currentRow, rLp);
            }
            final String iconKey = StreamRightDockConfig.ICONS.get(i);
            ImageButton ib = new ImageButton(context);
            ib.setScaleType(ImageView.ScaleType.FIT_CENTER);
            int p = dp(context, 10);
            ib.setPadding(p, p, p, p);
            ib.setContentDescription(iconKey);
            FluidMotion.installPressSpring(ib);
            ib.setOnClickListener(v -> {
                selectedIcon[0] = iconKey;
                refreshIcons.run();
            });
            LinearLayout.LayoutParams cellLp = new LinearLayout.LayoutParams(0, dp(context, 44), 1f);
            if (i % cols != 0) cellLp.setMarginStart(dp(context, 6));
            currentRow.addView(ib, cellLp);
            iconButtons.add(ib);
        }
        int remainder = StreamRightDockConfig.ICONS.size() % cols;
        if (remainder != 0 && currentRow != null) {
            for (int padIdx = remainder; padIdx < cols; padIdx++) {
                View spacer = new View(context);
                LinearLayout.LayoutParams spLp = new LinearLayout.LayoutParams(0, dp(context, 44), 1f);
                spLp.setMarginStart(dp(context, 6));
                currentRow.addView(spacer, spLp);
            }
        }

        // Fill presets now that refreshIcons exists
        for (int i = 0; i < StreamRightDockConfig.SHORTCUT_PRESETS.size(); i++) {
            StreamRightDockConfig.ShortcutPreset preset = StreamRightDockConfig.SHORTCUT_PRESETS.get(i);
            Button chip = new Button(context);
            chip.setAllCaps(false);
            chip.setText(preset.label(context));
            chip.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
            chip.setMinWidth(0);
            chip.setMinimumWidth(0);
            chip.setMinHeight(dp(context, 34));
            chip.setMinimumHeight(dp(context, 34));
            chip.setPadding(dp(context, 10), 0, dp(context, 10), 0);
            chip.setTextColor(ContextCompat.getColor(context, R.color.piulink_text_primary));
            GradientDrawable bg = new GradientDrawable();
            bg.setCornerRadius(dp(context, 999));
            bg.setColor(ContextCompat.getColor(context, R.color.piulink_surface_secondary));
            bg.setStroke(Math.max(1, dp(context, 1)), ContextCompat.getColor(context, R.color.airbuddy_input_rim));
            chip.setBackground(bg);
            chip.setStateListAnimator(null);
            FluidMotion.installPressSpring(chip);
            chip.setOnClickListener(v -> {
                int idx = keyCodes.indexOf(preset.keyCode);
                if (idx >= 0) {
                    selectedKey[0] = idx;
                    keySelector.setText(keyLabels.get(idx));
                }
                for (int m = 0; m < 4; m++) {
                    modBoxes[m].setChecked((preset.modifiers & modMasks[m]) != 0);
                }
                selectedIcon[0] = preset.icon;
                refreshIcons.run();
                if (nameInput.getText().toString().trim().isEmpty()) {
                    nameInput.setText(preset.label(context));
                }
            });
            LinearLayout.LayoutParams cLp = new LinearLayout.LayoutParams(-2, -2);
            if (i > 0) cLp.setMarginStart(dp(context, 6));
            presetRow.addView(chip, cLp);
        }

        // Update icon when function changes
        fnSelector.setOnClickListener(v -> {
            if (!isContextAlive(context)) return;
            ArrayAdapter<String> adapter = new ArrayAdapter<>(context, R.layout.detail_sheet_option, fnLabels);
            new TouchDialog(context)
                    .setTitle(zh ? "选择功能" : "Select action")
                    .setSingleChoiceItems(adapter, selectedFn[0], (d, which) -> {
                        selectedFn[0] = which;
                        fnSelector.setText(fnLabels.get(which));
                        StreamRightDockConfig.FunctionSpec spec = StreamRightDockConfig.FUNCTIONS.get(which);
                        selectedIcon[0] = spec.defaultIcon;
                        refreshIcons.run();
                        d.dismiss();
                    }).show();
        });

        Runnable refreshType = () -> {
            boolean shortcut = draft.isShortcut();
            fnSection.setVisibility(shortcut ? View.GONE : View.VISIBLE);
            keySection.setVisibility(shortcut ? View.VISIBLE : View.GONE);
            applyTabState(context, fnTab, !shortcut);
            applyTabState(context, keyTab, shortcut);
        };
        fnTab.setOnClickListener(v -> {
            draft.type = StreamRightDockConfig.TYPE_FUNCTION;
            if (StreamRightDockConfig.findFunction(draft.action) == null) {
                draft.action = StreamRightDockConfig.FUNCTIONS.get(selectedFn[0]).id;
            }
            refreshType.run();
        });
        keyTab.setOnClickListener(v -> {
            draft.type = StreamRightDockConfig.TYPE_SHORTCUT;
            refreshType.run();
        });

        refreshType.run();
        refreshIcons.run();

        ScrollView scroll = new ScrollView(context);
        scroll.addView(form);
        if (!isContextAlive(context)) return;
        new TouchDialog(context)
                .setTitle(zh ? "编辑右侧按钮" : "Edit right button")
                .setView(scroll)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(android.R.string.ok, (d, w) -> {
                    String customLabel = nameInput.getText().toString().trim();
                    if (draft.isShortcut()) {
                        int code = keyCodes.get(Math.max(0, Math.min(selectedKey[0], keyCodes.size() - 1)));
                        byte mods = 0;
                        for (int m = 0; m < 4; m++) if (modBoxes[m].isChecked()) mods |= modMasks[m];
                        draft.keyCode = code;
                        draft.modifiers = mods;
                        draft.action = "";
                    } else {
                        StreamRightDockConfig.FunctionSpec spec = StreamRightDockConfig.FUNCTIONS.get(
                                Math.max(0, Math.min(selectedFn[0], StreamRightDockConfig.FUNCTIONS.size() - 1)));
                        draft.action = spec.id;
                        draft.keyCode = 0;
                        draft.modifiers = 0;
                    }
                    draft.icon = selectedIcon[0];
                    draft.label = customLabel;
                    callback.onSave(draft);
                })
                .show();
    }

    private static Button smallActionButton(Context ctx, String text, boolean enabled, View.OnClickListener click) {
        Button b = new Button(ctx, null, android.R.attr.borderlessButtonStyle);
        b.setText(text);
        b.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f);
        b.setTextColor(ContextCompat.getColor(ctx, R.color.piulink_text_primary));
        b.setMinWidth(0);
        b.setMinimumWidth(0);
        b.setMinHeight(0);
        b.setMinimumHeight(0);
        b.setPadding(0, 0, 0, 0);
        b.setAlpha(enabled ? 1f : 0.28f);
        b.setEnabled(enabled);
        b.setOnClickListener(click);
        b.setLayoutParams(new LinearLayout.LayoutParams(dp(ctx, 32), dp(ctx, 32)));
        return b;
    }

    private static Button pillButton(Context ctx, String text, View.OnClickListener click) {
        Button b = new Button(ctx);
        b.setText(text);
        b.setAllCaps(false);
        b.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
        b.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        b.setTextColor(ContextCompat.getColor(ctx, R.color.piulink_text_primary));
        GradientDrawable bg = new GradientDrawable();
        bg.setCornerRadius(dp(ctx, 10));
        bg.setColor(ContextCompat.getColor(ctx, R.color.piulink_surface_secondary));
        bg.setStroke(Math.max(1, dp(ctx, 1)), ContextCompat.getColor(ctx, R.color.airbuddy_input_rim));
        b.setBackground(bg);
        b.setStateListAnimator(null);
        b.setMinHeight(dp(ctx, 42));
        b.setOnClickListener(click);
        FluidMotion.installPressSpring(b);
        return b;
    }

    private static void styleTab(Context ctx, Button b, String text) {
        b.setText(text);
        b.setAllCaps(false);
        b.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
        b.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        b.setStateListAnimator(null);
        FluidMotion.installPressSpring(b);
    }

    private static void applyTabState(Context ctx, Button b, boolean active) {
        GradientDrawable bg = new GradientDrawable();
        bg.setCornerRadius(dp(ctx, 10));
        if (active) {
            bg.setColor(ContextCompat.getColor(ctx, R.color.piulink_blue));
            b.setTextColor(ContextCompat.getColor(ctx, R.color.piulink_on_accent));
        } else {
            bg.setColor(ContextCompat.getColor(ctx, R.color.piulink_surface_secondary));
            bg.setStroke(Math.max(1, dp(ctx, 1)), ContextCompat.getColor(ctx, R.color.airbuddy_input_rim));
            b.setTextColor(ContextCompat.getColor(ctx, R.color.piulink_text_primary));
        }
        b.setBackground(bg);
    }

    private static TextView sectionLabel(Context ctx, String text) {
        TextView tv = new TextView(ctx);
        tv.setText(text);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        tv.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        tv.setTextColor(ContextCompat.getColor(ctx, R.color.piulink_text_secondary));
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-1, -2);
        lp.topMargin = dp(ctx, 12);
        tv.setLayoutParams(lp);
        return tv;
    }

    private static Button selectorButton(Context ctx, LinearLayout parent, String title,
                                         List<String> entries, int[] selected, Runnable onChanged) {
        parent.addView(sectionLabel(ctx, title));
        Button selector = new Button(ctx);
        selector.setAllCaps(false);
        selector.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
        selector.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f);
        selector.setTextColor(ContextCompat.getColor(ctx, R.color.piulink_text_primary));
        selector.setBackgroundResource(R.drawable.bg_text_field);
        selector.setMinHeight(dp(ctx, 44));
        selector.setPaddingRelative(dp(ctx, 14), dp(ctx, 8), dp(ctx, 12), dp(ctx, 8));
        selector.setCompoundDrawablesRelativeWithIntrinsicBounds(0, 0, R.drawable.ic_section_next, 0);
        selector.setStateListAnimator(null);
        if (!entries.isEmpty()) {
            selector.setText(entries.get(Math.max(0, Math.min(selected[0], entries.size() - 1))));
        }
        FluidMotion.installPressSpring(selector);
        selector.setOnClickListener(v -> {
            if (!isContextAlive(ctx)) return;
            ArrayAdapter<String> adapter = new ArrayAdapter<>(ctx, R.layout.detail_sheet_option, entries);
            new TouchDialog(ctx)
                    .setTitle(title)
                    .setSingleChoiceItems(adapter, selected[0], (d, which) -> {
                        if (which >= 0 && which < entries.size()) {
                            selected[0] = which;
                            selector.setText(entries.get(which));
                            if (onChanged != null) onChanged.run();
                        }
                        d.dismiss();
                    }).show();
        });
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, -2);
        lp.topMargin = dp(ctx, 4);
        parent.addView(selector, lp);
        return selector;
    }

    private static int dp(Context ctx, float value) {
        return Math.round(value * ctx.getResources().getDisplayMetrics().density);
    }
}
