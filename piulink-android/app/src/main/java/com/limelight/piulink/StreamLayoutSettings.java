package com.limelight.piulink;

import android.app.AlertDialog;
import android.content.Context;
import android.content.SharedPreferences;
import android.preference.CheckBoxPreference;
import android.preference.Preference;
import android.preference.PreferenceManager;
import android.preference.PreferenceScreen;
import android.widget.ListView;
import android.widget.LinearLayout;
import android.widget.SeekBar;
import android.widget.TextView;
import com.limelight.R;

public final class StreamLayoutSettings {
    private StreamLayoutSettings() {}

    public static Preference create(PreferenceManager manager, Context context) {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        Preference page = new Preference(context);
        page.setTitle(R.string.stream_layout_title);
        page.setSummary(R.string.stream_layout_summary);
        String[] sections = context.getResources().getStringArray(R.array.layout_regions);
        String[] labels = context.getResources().getStringArray(R.array.layout_values);
        PreferenceScreen[] panels = new PreferenceScreen[sections.length];
        for (int i = 0; i < sections.length; i++) {
            PreferenceScreen group = manager.createPreferenceScreen(context);
            group.setTitle(sections[i]);
            panels[i] = group;
            if (i == 0) {
                toggle(group, StreamLayout.BAR, R.string.drawer_shortcuts, StreamLayout.barEnabled(prefs));
                toggle(group, StreamLayout.TWO_ROWS, R.string.two_shortcut_rows, false);
                Preference edit = new Preference(context);
                edit.setTitle(R.string.edit_shortcuts);
                edit.setOnPreferenceClickListener(p -> { StreamKeysPreference.editShortcuts(context, () -> {}); return true; });
                group.addPreference(edit);
            } else if (i == 1) {
                toggle(group, StreamLayout.PC, R.string.use_pc_keyboard, false);
                toggle(group, StreamLayout.HIDE_BAR, R.string.layout_hide_bar, false);
                toggle(group, StreamLayout.FUNCTION_ROW, R.string.layout_function_row, true);
                toggle(group, StreamLayout.LOCK_MODS, R.string.layout_lock_mods, false);
            } else if (i == 3) {
                toggle(group, StreamLayout.RIGHT_DOCK, R.string.stream_right_dock_visible, true);
                Preference dockButtons = new Preference(context);
                dockButtons.setKey(StreamRightDockConfig.PREF_KEY);
                dockButtons.setTitle(StreamRightDockConfig.isChinese(context) ? "右侧按钮自定义" : "Customize right buttons");
                dockButtons.setSummary(StreamRightDockConfig.summary(context, prefs));
                dockButtons.setOnPreferenceClickListener(p -> {
                    StreamRightDockEditor.show(context, () -> dockButtons.setSummary(StreamRightDockConfig.summary(context, prefs)));
                    return true;
                });
                group.addPreference(dockButtons);
            }
            for (StreamLayout field : StreamLayout.values()) {
                if (field.group != i) continue;
                Preference row = new Preference(context);
                row.setPersistent(false);
                row.setKey(field.key());
                row.setTitle(labels[field.ordinal()]);
                row.setSummary(field.read(prefs) + " " + field.unit);
                row.setOnPreferenceClickListener(p -> { adjust(context, prefs, field, row); return true; });
                group.addPreference(row);
            }
        }
        page.setOnPreferenceClickListener(p -> {
            showSections(context, sections, panels);
            return true;
        });
        return page;
    }

    private static void showSections(Context context, String[] names, PreferenceScreen[] panels) {
        new AlertDialog.Builder(context).setTitle(R.string.stream_layout_title)
                .setItems(names, (d, index) -> {
                    ListView list = new ListView(context);
                    SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
                    PreferenceScreen group = panels[index];
                    java.util.Map<String, ?> before = prefs.getAll();
                    StreamLayoutPreview preview = new StreamLayoutPreview(context, prefs, index == 1);
                    int inset = Math.round(16 * context.getResources().getDisplayMetrics().density);
                    preview.setPadding(inset, 0, inset, 0);
                    list.addHeaderView(preview, null, false);
                    group.bind(list);
                    AlertDialog panel = new AlertDialog.Builder(context).setTitle(names[index]).setView(list)
                            .setNegativeButton(R.string.navigate_back, (child,w) -> showSections(context, names, panels))
                            .setNeutralButton(R.string.preview_undo, null)
                            .setPositiveButton(android.R.string.ok, null).create();
                    panel.setOnShowListener(shown -> panel.getButton(AlertDialog.BUTTON_NEUTRAL).setOnClickListener(v -> {
                        SharedPreferences.Editor editor = prefs.edit();
                        java.util.Set<String> keys = new java.util.HashSet<>(prefs.getAll().keySet());
                        keys.addAll(before.keySet());
                        for (int i=0; i<group.getPreferenceCount(); i++) {
                            String key = group.getPreference(i).getKey();
                            if (key != null) keys.add(key);
                        }
                        if (index == 0) {
                            keys.add("checkbox_shortcut_rail");
                            keys.add("bottom_shortcut_mode");
                        }
                        for (String key : keys) {
                            boolean shortcutPanelKey = index == 0 && (
                                    key.equals("stream.shortcut.order")
                                    || key.startsWith("stream.chord.")
                                    || key.equals("checkbox_shortcut_rail")
                                    || key.equals("bottom_shortcut_mode"));
                            if (group.findPreference(key) == null && !shortcutPanelKey) continue;
                            Object old = before.get(key);
                            if (old instanceof Boolean) editor.putBoolean(key, (Boolean)old);
                            else if (old instanceof Integer) editor.putInt(key, (Integer)old);
                            else if (old instanceof String) editor.putString(key, (String)old);
                            else editor.remove(key);
                        }
                        editor.apply();
                        for (StreamLayout field : StreamLayout.values()) {
                            Preference item = group.findPreference(field.key());
                            if (item != null) item.setSummary(field.read(prefs) + " " + field.unit);
                        }
                        Preference dockButtons = group.findPreference(StreamRightDockConfig.PREF_KEY);
                        if (dockButtons != null) dockButtons.setSummary(StreamRightDockConfig.summary(context, prefs));
                        for (int i=0; i<group.getPreferenceCount(); i++) {
                            Preference item = group.getPreference(i);
                            if (item instanceof CheckBoxPreference) {
                                String key = item.getKey();
                                boolean fallback = key.equals(StreamLayout.FUNCTION_ROW) ||
                                        key.equals(StreamLayout.RIGHT_DOCK) ||
                                        (key.equals(StreamLayout.BAR) && StreamLayout.barEnabled(prefs));
                                ((CheckBoxPreference)item).setChecked(prefs.getBoolean(key, fallback));
                            }
                        }
                    }));
                    panel.setOnCancelListener(child -> showSections(context, names, panels));
                    panel.show();
                })
                .setNegativeButton(android.R.string.cancel, null).show();
    }

    private static void toggle(PreferenceScreen group, String key, int title, boolean fallback) {
        CheckBoxPreference item = new CheckBoxPreference(group.getContext());
        item.setKey(key);
        item.setTitle(title);
        item.setDefaultValue(fallback);
        item.setWidgetLayoutResource(R.layout.detail_checkbox_widget);
        if (StreamLayout.BAR.equals(key)) {
            item.setOnPreferenceChangeListener((pref, newValue) -> {
                if (newValue instanceof Boolean) {
                    SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(group.getContext());
                    StreamLayout.syncBarEnabled(prefs, (Boolean) newValue);
                }
                return true;
            });
        } else if (StreamLayout.RIGHT_DOCK.equals(key)) {
            item.setOnPreferenceChangeListener((pref, newValue) -> {
                if (newValue instanceof Boolean && !(Boolean) newValue) {
                    SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(group.getContext());
                    if (StreamLayout.leftHandleHidden(prefs)) {
                        android.widget.Toast.makeText(
                                group.getContext(),
                                "请先显示左侧悬浮球，避免隐藏所有菜单入口",
                                android.widget.Toast.LENGTH_SHORT).show();
                        return false;
                    }
                }
                return true;
            });
        }
        group.addPreference(item);
    }

    private static void adjust(Context ctx, SharedPreferences prefs, StreamLayout field, Preference row) {
        LinearLayout body = new LinearLayout(ctx);
        body.setOrientation(LinearLayout.VERTICAL);
        int pad = Math.round(20 * ctx.getResources().getDisplayMetrics().density);
        body.setPadding(pad, pad / 2, pad, 0);
        TextView value = new TextView(ctx);
        SeekBar seek = new SeekBar(ctx);
        seek.setContentDescription(row.getTitle());
        seek.setMax(field.max - field.min);
        seek.setProgress(field.read(prefs) - field.min);
        StreamLayoutPreview preview = new StreamLayoutPreview(ctx, prefs, field.group == 1);
        body.addView(preview);
        body.addView(value);
        body.addView(seek);
        Runnable render = () -> {
            int selected = field.min + seek.getProgress();
            String line = selected + " " + field.unit;
            preview.propose(field, selected);
            value.setText(line);
        };
        render.run();
        seek.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            public void onProgressChanged(SeekBar bar, int progress, boolean user) { render.run(); }
            public void onStartTrackingTouch(SeekBar bar) {}
            public void onStopTrackingTouch(SeekBar bar) {}
        });
        android.widget.ScrollView scroll = new android.widget.ScrollView(ctx);
        scroll.addView(body);
        AlertDialog dialog = new AlertDialog.Builder(ctx).setTitle(row.getTitle()).setView(scroll)
                .setNegativeButton(android.R.string.cancel, null)
                .setNeutralButton(R.string.layout_default, null)
                .setPositiveButton(android.R.string.ok, (d,w) -> {
                    int selected = field.min + seek.getProgress();
                    prefs.edit().putInt(field.key(), selected).apply();
                    row.setSummary(selected + " " + field.unit);
                }).create();
        dialog.setOnShowListener(d -> dialog.getButton(AlertDialog.BUTTON_NEUTRAL).setOnClickListener(
                v -> seek.setProgress(field.standard - field.min)));
        dialog.show();
    }
}
