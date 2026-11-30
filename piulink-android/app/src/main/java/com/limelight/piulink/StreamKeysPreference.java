package com.limelight.piulink;

import android.app.AlertDialog;
import android.content.Context;
import android.preference.Preference;
import android.preference.PreferenceManager;
import android.util.AttributeSet;
import android.view.View;
import android.widget.*;
import com.limelight.R;
import java.util.ArrayList;
import java.util.List;

public final class StreamKeysPreference extends Preference {
    public StreamKeysPreference(Context context, AttributeSet attrs) { super(context, attrs); }

    public static void editShortcuts(Context context, Runnable changed) {
        StreamKeysPreference editor = new StreamKeysPreference(context, null);
        editor.setTitle(R.string.edit_shortcuts);
        editor.showShortcutEditor(changed);
    }

    @Override protected void onClick() {
        if ("edit_shortcut_rail_chords".equals(getKey())) showShortcutEditor(() -> {});
        else new KeyMappingEditor(getContext()).show();
    }

    private void showShortcutEditor(Runnable changed) {
        Context ctx = getContext();
        KeyboardCustomization config = new KeyboardCustomization(PreferenceManager.getDefaultSharedPreferences(ctx));
        ArrayList<Integer> choices = new ArrayList<>(KeyboardCustomization.KEYS);
        choices.removeIf(key -> KeyboardCustomization.modifier(key) != 0);
        LinearLayout form = new LinearLayout(ctx);
        form.setOrientation(LinearLayout.VERTICAL);
        int inset = (int)(20 * ctx.getResources().getDisplayMetrics().density);
        form.setPadding(inset, inset/2, inset, 0);
        List<String> sources = new ArrayList<>();
        String[] names = ctx.getResources().getStringArray(R.array.edit_chord_names);
        for (int i = 0; i < names.length; i++) {
            String id = KeyboardCustomization.ACTIONS[i];
            sources.add(names[i] + " · " + KeyboardCustomization.label(config.chord(id)));
        }
        Spinner source = select(form, R.string.edit_button, sources);
        ArrayList<String> labels = new ArrayList<>();
        for (int key : choices) labels.add(KeyboardCustomization.label(key));
        Spinner target = select(form, R.string.edit_remote_key, labels);
        ArrayList<String> positions = new ArrayList<>();
        for (int i = 1; i <= KeyboardCustomization.ACTIONS.length; i++) positions.add(String.valueOf(i));
        Spinner position = select(form, R.string.shortcut_position, positions);
        CheckBox[] modifiers = new CheckBox[4];
        String[] modifierNames = {"Ctrl","Alt","Shift","Win"};
        int[] masks = {2,4,1,8};
        LinearLayout group = new LinearLayout(ctx);
        addHelp(form, R.string.why_editor_mods);
        form.addView(group);
        for (int i = 0; i < modifiers.length; i++) {
            modifiers[i] = new CheckBox(ctx);
            modifiers[i].setText(modifierNames[i]);
            group.addView(modifiers[i], new LinearLayout.LayoutParams(0, -2, 1));
        }
        source.setOnItemSelectedListener(new AdapterView.OnItemSelectedListener() {
            public void onNothingSelected(AdapterView<?> parent) {}
            public void onItemSelected(AdapterView<?> parent, View view, int index, long id) {
                position.setSelection(config.shortcutOrder().indexOf(KeyboardCustomization.ACTIONS[index]));
                ShortcutChord chord = config.chord(KeyboardCustomization.ACTIONS[index]);
                target.setSelection(choices.indexOf(chord.getKeyCode()));
                for (int i = 0; i < modifiers.length; i++) modifiers[i].setChecked((chord.getModifiers() & masks[i]) != 0);
            }
        });
        ScrollView scroll = new ScrollView(ctx);
        scroll.addView(form);
        new AlertDialog.Builder(ctx).setTitle(getTitle()).setView(scroll)
            .setNegativeButton(android.R.string.cancel,null)
            .setNeutralButton(R.string.edit_restore_key,(d,w)-> {
                int index=source.getSelectedItemPosition();
                String id = KeyboardCustomization.ACTIONS[index];
                ShortcutChord original = ShortcutChord.forAction(id);
                config.setChord(id, original.getKeyCode(), original.getModifiers());
                config.moveShortcut(id, index);
                changed.run();
            })
            .setPositiveButton(android.R.string.ok,(d,w)-> {
                int index=source.getSelectedItemPosition(), code=choices.get(target.getSelectedItemPosition());
                byte mods = 0;
                for (int i = 0; i < modifiers.length; i++) if (modifiers[i].isChecked()) mods |= masks[i];
                config.setChord(KeyboardCustomization.ACTIONS[index], code, mods);
                config.moveShortcut(KeyboardCustomization.ACTIONS[index], position.getSelectedItemPosition());
                changed.run();
            }).show();
    }

    private void addHelp(LinearLayout form, int message) {
        LinearLayout header = new LinearLayout(getContext());
        TextView title = new TextView(getContext());
        title.setText("Ctrl / Alt / Shift / Win");
        header.addView(title);
        form.addView(header);
        addHelp(header, title.getText(), message);
    }
    private void addHelp(LinearLayout header, CharSequence title, int message) {
        Button button = new Button(getContext(), null, android.R.attr.borderlessButtonStyle);
        button.setText("?");
        button.setMinWidth(0);
        button.setMinimumWidth(0);
        button.setContentDescription(getContext().getString(R.string.setting_help_label));
        header.addView(button);
        button.setOnClickListener(v -> SettingHelpButton.show(v, title, message));
    }

    private Spinner select(LinearLayout form,int title,List<String> entries) {
        TextView label=new TextView(getContext());
        label.setText(title);
        LinearLayout header = new LinearLayout(getContext());
        header.setGravity(android.view.Gravity.CENTER_VERTICAL);
        header.addView(label);
        form.addView(header);
        if (title != R.string.shortcut_position) addHelp(header, label.getText(), title == R.string.edit_remote_key ? R.string.why_editor_target : R.string.why_editor_source);
        Spinner spinner=new Spinner(getContext(),Spinner.MODE_DROPDOWN);
        spinner.setContentDescription(getContext().getString(title));
        ArrayAdapter<String> options=new ArrayAdapter<>(getContext(),android.R.layout.simple_spinner_item,entries);
        options.setDropDownViewResource(android.R.layout.simple_spinner_dropdown_item);
        spinner.setAdapter(options);
        form.addView(spinner,new LinearLayout.LayoutParams(-1,-2));
        return spinner;
    }
}
