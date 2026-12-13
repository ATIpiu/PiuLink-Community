package com.limelight.piulink;

import androidx.core.content.ContextCompat;

import android.app.Activity;
import android.content.Intent;
import android.content.SharedPreferences;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Build;
import android.preference.PreferenceManager;
import android.text.TextUtils;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.HorizontalScrollView;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.limelight.BuildConfig;
import com.limelight.R;
import com.limelight.preferences.LogActivity;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.UpdateActivity;
import com.limelight.utils.FluidMotion;
import com.limelight.utils.TailscaleLauncher;

import java.text.NumberFormat;
import java.util.Arrays;
import java.util.function.IntConsumer;

/**
 * Calm, cohesive mobile settings overview:
 * 1 top Quality & Bitrate summary card + 5 uniform Inset Grouped List cards matching desktop PiuLink.
 */
public final class MobileSettingsOverview extends LinearLayout {
    private final Activity activity;
    private final LinearLayout leftColumn, rightColumn;
    private final QualityModeBar modes;
    private final View quality, presetRow;
    private final HorizontalScrollView fixedPresetScroll;
    private final LinearLayout fixedPresetRow;
    private final TextView bitrate, resChip, fpsChip;
    private final TextView codecValue, touchValue, soundValue, hwPadValue,
            gamepadValue, hostValue, themeValue, versionValue;
    private final CheckBox perfSwitch, pipSwitch;
    private final View perfRow, pipRow;
    private final String[] modeValues;
    private static final int[] QUICK_BITRATES_KBPS = {10_000, 20_000, 35_000, 60_000, 100_000};
    private final Button[] quickBitrateChips = new Button[QUICK_BITRATES_KBPS.length];
    private int columns;

    public MobileSettingsOverview(Activity activity, IntConsumer open, View[] sections) {
        super(activity);
        this.activity = activity;
        setOrientation(VERTICAL);
        setGravity(Gravity.TOP);
        setPadding(0, 0, 0, dp(24));
        leftColumn = column();
        rightColumn = column();
        addView(leftColumn);
        addView(rightColumn);

        // 1. 画面与编码 (Display & Codec) — aligns heading top with right column
        addSectionHeading(leftColumn, R.string.settings_group_display, true);
        LinearLayout studioCard = (LinearLayout) activity.getLayoutInflater()
                .inflate(R.layout.settings_quality_card, leftColumn, false);
        leftColumn.addView(studioCard);
        quality = sections[0] = studioCard.findViewById(R.id.settingsQualityEntry);
        bitrate = studioCard.findViewById(R.id.settingsBitrateValue);
        resChip = studioCard.findViewById(R.id.settingsResolutionChip);
        fpsChip = studioCard.findViewById(R.id.settingsFpsChip);
        modes = studioCard.findViewById(R.id.settingsModes);
        presetRow = studioCard.findViewById(R.id.settingsPresetRow);
        View presetHelp = studioCard.findViewById(R.id.settingsPresetHelp);
        if (presetHelp != null) {
            presetHelp.setVisibility(GONE);
        }
        FluidMotion.installPressSpring(quality, 0.982f);
        quality.setOnClickListener(v -> open.accept(0));

        modeValues = getResources().getStringArray(R.array.auto_bitrate_mode_values);
        String[] names = getResources().getStringArray(R.array.auto_bitrate_mode_names);
        for (int i = 0; i < modeValues.length; i++) {
            Button choice = new Button(activity);
            String value = modeValues[i];
            choice.setText(names[i]);
            choice.setTextSize(13.5f);
            choice.setAllCaps(false);
            choice.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
            choice.setMinWidth(0);
            choice.setMinimumWidth(0);
            choice.setMinimumHeight(dp(40));
            choice.setPadding(dp(4), 0, dp(4), 0);
            choice.setStateListAnimator(null);
            choice.setTextColor(ContextCompat.getColorStateList(activity, R.color.settings_mode_text));
            choice.setBackgroundResource(R.drawable.bg_settings_mode);
            FluidMotion.installPressSpring(choice);
            choice.setOnClickListener(v -> {
                PreferenceConfiguration.setAutomaticBitrateMode(activity, value);
                refresh(true);
            });
            modes.addView(choice, new LayoutParams(0, -2, 1));
        }

        // Inline Fixed-Bitrate Preset Chips (visible when Auto Bitrate is OFF)
        fixedPresetScroll = new HorizontalScrollView(activity);
        fixedPresetScroll.setHorizontalScrollBarEnabled(false);
        fixedPresetScroll.setPaddingRelative(dp(16), dp(2), dp(16), dp(4));
        fixedPresetScroll.setClipToPadding(false);
        fixedPresetRow = new LinearLayout(activity);
        fixedPresetRow.setOrientation(HORIZONTAL);
        fixedPresetScroll.addView(fixedPresetRow);
        for (int i = 0; i < QUICK_BITRATES_KBPS.length; i++) {
            final int kbps = QUICK_BITRATES_KBPS[i];
            Button chip = new Button(activity);
            chip.setText((kbps / 1000) + " Mbps");
            chip.setAllCaps(false);
            chip.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
            chip.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
            chip.setMinWidth(0);
            chip.setMinimumWidth(0);
            chip.setMinHeight(dp(34));
            chip.setMinimumHeight(dp(34));
            chip.setPadding(dp(12), 0, dp(12), 0);
            chip.setStateListAnimator(null);
            FluidMotion.installPressSpring(chip);
            chip.setOnClickListener(v -> {
                PreferenceManager.getDefaultSharedPreferences(activity).edit()
                        .putInt("seekbar_bitrate_kbps", kbps)
                        .apply();
                refresh(true);
            });
            LayoutParams lp = new LayoutParams(-2, -2);
            if (i > 0) lp.setMarginStart(dp(6));
            fixedPresetRow.addView(chip, lp);
            quickBitrateChips[i] = chip;
        }
        studioCard.addView(fixedPresetScroll, new LayoutParams(-1, -2));

        // Video codec & advanced picture card directly under studioCard (no duplicate quality row)
        LinearLayout displayCard = createGroupCard(leftColumn);
        ((LayoutParams) displayCard.getLayoutParams()).topMargin = dp(10);
        codecValue = addSectionRow(displayCard, R.string.settings_row_codec_advanced, 7, false, open, sections);

        // 2. 触控与键盘 (Touch & Keyboard)
        addSectionHeading(leftColumn, R.string.settings_group_input, false);
        LinearLayout inputCard = createGroupCard(leftColumn);
        touchValue = addSectionRow(inputCard, R.string.settings_row_touch_pointer, 3, true, open, sections);
        addActionRow(inputCard, R.string.settings_row_shortcuts_mapping, false, false,
                () -> new KeyMappingEditor(activity).show());

        // 3. 外观与体验 (Appearance & Experience) — balanced in left column
        addSectionHeading(leftColumn, R.string.settings_group_appearance, false);
        LinearLayout appearanceCard = createGroupCard(leftColumn);
        themeValue = addSectionRow(appearanceCard, R.string.settings_row_appearance_theme, 6, true, open, sections);
        View[] perfRowOut = new View[1];
        perfSwitch = addSwitchRow(appearanceCard, R.string.settings_row_perf_overlay,
                "checkbox_enable_perf_overlay", false, true, perfRowOut);
        perfRow = perfRowOut[0];
        View[] pipRowOut = new View[1];
        pipSwitch = addSwitchRow(appearanceCard, R.string.settings_row_pip,
                "checkbox_enable_pip", true, false, pipRowOut);
        pipRow = pipRowOut[0];

        // 4. 声音与手柄 (Audio & Controllers) — aligns heading top with left column
        addSectionHeading(rightColumn, R.string.settings_group_audio_gamepad, true);
        LinearLayout audioGamepadCard = createGroupCard(rightColumn);
        soundValue = addSectionRow(audioGamepadCard, R.string.settings_row_sound_channels, 1, true, open, sections);
        hwPadValue = addSectionRow(audioGamepadCard, R.string.settings_row_external_gamepad, 2, true, open, sections);
        gamepadValue = addSectionRow(audioGamepadCard, R.string.settings_row_virtual_gamepad, 4, true, open, sections);
        hostValue = addSectionRow(audioGamepadCard, R.string.settings_row_host_options, 5, false, open, sections);

        // 5. 工具与帮助 (Tools & Help)
        addSectionHeading(rightColumn, R.string.settings_group_tools, false);
        LinearLayout toolsCard = createGroupCard(rightColumn);
        addActionRow(toolsCard, R.string.settings_row_view_logs, false, true,
                () -> activity.startActivity(new Intent(activity, LogActivity.class)));
        versionValue = addActionRow(toolsCard, R.string.check_for_update, true, true,
                () -> {
                    activity.startActivity(new Intent(activity, UpdateActivity.class));
                    PiuLinkTransitions.applyModalEnter(activity);
                });
        addActionRow(toolsCard, R.string.settings_row_tailscale, false, true,
                () -> TailscaleLauncher.openAppOrPlayStore(activity));
        addActionRow(toolsCard, R.string.settings_connection_guide, false, true,
                () -> activity.startActivity(new Intent(activity, SetupActivity.class)));
        addActionRow(toolsCard, R.string.beginner_guide, false, false,
                () -> activity.startActivity(new Intent(activity, BeginnerGuideActivity.class)));
    }

    public void refresh() {
        refresh(false);
    }

    private void refresh(boolean animate) {
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(activity);
        SharedPreferences store = PreferenceManager.getDefaultSharedPreferences(activity);
        NumberFormat number = NumberFormat.getNumberInstance();
        number.setMaximumFractionDigits(2);
        String current = prefs.autoBitrate ? activity.getString(R.string.settings_quality_auto)
                : activity.getString(R.string.settings_quality_manual, number.format(prefs.bitrate / 1000.0));
        bitrate.setText(current);
        if (resChip != null) {
            boolean smart = store.getBoolean("checkbox_smart_display", true);
            resChip.setText(smart ? activity.getString(R.string.settings_chip_smart_res)
                    : prefs.width + " × " + prefs.height);
        }
        if (fpsChip != null) {
            fpsChip.setText(prefs.fps + " FPS");
        }
        String mode = prefs.autoBitrate ? current : activity.getString(R.string.settings_quality_fixed) + " · " + current;
        quality.setContentDescription(activity.getString(R.string.settings_quality) + " · " + mode);

        presetRow.setVisibility(prefs.autoBitrate ? VISIBLE : GONE);
        modes.setVisibility(prefs.autoBitrate ? VISIBLE : GONE);
        fixedPresetScroll.setVisibility(prefs.autoBitrate ? GONE : VISIBLE);

        int selectedMode = Arrays.asList(modeValues).indexOf(prefs.autoBitrateMode);
        modes.select(selectedMode >= 0 ? selectedMode : Arrays.asList(modeValues).indexOf("balanced"), animate);

        float density = getResources().getDisplayMetrics().density;
        for (int i = 0; i < QUICK_BITRATES_KBPS.length; i++) {
            boolean active = !prefs.autoBitrate && Math.abs(prefs.bitrate - QUICK_BITRATES_KBPS[i]) < 500;
            GradientDrawable bg = new GradientDrawable();
            bg.setCornerRadius(999 * density);
            if (active) {
                bg.setColor(ContextCompat.getColor(activity, R.color.piulink_blue));
            } else {
                bg.setColor(ContextCompat.getColor(activity, R.color.piulink_surface_secondary));
                bg.setStroke(Math.max(1, Math.round(density)), ContextCompat.getColor(activity, R.color.airbuddy_input_rim));
            }
            quickBitrateChips[i].setBackground(bg);
            quickBitrateChips[i].setTextColor(ContextCompat.getColor(activity, active ? R.color.piulink_on_accent : R.color.piulink_text_primary));
        }

        String rawCodec = store.getString("video_format", "auto");
        codecValue.setText(MobileSettingsSection.ADVANCED.option(activity, rawCodec, activity.getText(R.string.detail_auto)));
        touchValue.setText(prefs.touchscreenTrackpad ? R.string.settings_touch_trackpad : R.string.settings_touch_direct);
        soundValue.setText(PreferenceConfiguration.getAudioConfigurationLabel(activity));
        hwPadValue.setText(prefs.multiController ? R.string.detail_separate_pads : R.string.detail_one_pad);
        gamepadValue.setText(prefs.onscreenController ? R.string.settings_on_state : R.string.settings_off_state);
        hostValue.setText(prefs.playHostAudio ? R.string.detail_both_devices : R.string.detail_client_only);

        String rawTheme = store.getString("display_theme", "dark");
        String[] themeNames = getResources().getStringArray(R.array.display_theme_names);
        String[] themeValues = getResources().getStringArray(R.array.display_theme_values);
        int themeIdx = Arrays.asList(themeValues).indexOf(rawTheme);
        themeValue.setText(themeIdx >= 0 && themeIdx < themeNames.length ? themeNames[themeIdx] : rawTheme);

        boolean perfOn = store.getBoolean("checkbox_enable_perf_overlay", false);
        perfSwitch.setChecked(perfOn);
        perfRow.setContentDescription(activity.getString(R.string.settings_row_perf_overlay) + " · "
                + activity.getString(perfOn ? R.string.settings_on_state : R.string.settings_off_state));

        boolean pipOn = store.getBoolean("checkbox_enable_pip", true);
        pipSwitch.setChecked(pipOn);
        pipRow.setContentDescription(activity.getString(R.string.settings_row_pip) + " · "
                + activity.getString(pipOn ? R.string.settings_on_state : R.string.settings_off_state));

        if (versionValue != null) {
            versionValue.setText("v" + BuildConfig.VERSION_NAME);
        }
    }

    private void addSectionHeading(LinearLayout parent, int titleRes, boolean first) {
        TextView heading = label(12.5f, R.color.piulink_text_secondary);
        heading.setText(titleRes);
        heading.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        if (Build.VERSION.SDK_INT >= 28) heading.setAccessibilityHeading(true);
        LayoutParams lp = new LayoutParams(-1, -2);
        lp.topMargin = first ? dp(2) : dp(16);
        heading.setPaddingRelative(dp(8), dp(2), dp(8), dp(8));
        parent.addView(heading, lp);
    }

    private LinearLayout createGroupCard(LinearLayout parent) {
        LinearLayout card = column();
        card.setBackgroundResource(R.drawable.bg_detail_row_single);
        card.setClipToOutline(true);
        parent.addView(card, new LayoutParams(-1, -2));
        return card;
    }

    private void addDivider(LinearLayout card) {
        View divider = new View(activity);
        divider.setBackgroundColor(ContextCompat.getColor(activity, R.color.airbuddy_inner_divider));
        LayoutParams divParams = new LayoutParams(-1, 1);
        divParams.setMarginStart(dp(16));
        divParams.setMarginEnd(dp(16));
        card.addView(divider, divParams);
    }

    private TextView addSectionRow(LinearLayout card, int titleRes, int sectionIndex,
                                   boolean showBottomDivider, IntConsumer open, View[] sections) {
        View[] rowOut = new View[1];
        TextView value = addNavigationRow(card, titleRes, true, showBottomDivider, () -> open.accept(sectionIndex), rowOut);
        sections[sectionIndex] = rowOut[0];
        return value;
    }

    private TextView addActionRow(LinearLayout card, int titleRes, boolean showValue,
                                  boolean showBottomDivider, Runnable action) {
        return addNavigationRow(card, titleRes, showValue, showBottomDivider, action, null);
    }

    private TextView addNavigationRow(LinearLayout card, int titleRes, boolean showValue,
                                      boolean showBottomDivider, Runnable action, View[] rowOut) {
        LinearLayout line = new LinearLayout(activity);
        line.setOrientation(HORIZONTAL);
        line.setGravity(Gravity.CENTER_VERTICAL);
        line.setMinimumHeight(dp(52));
        line.setPaddingRelative(dp(16), dp(12), dp(16), dp(12));
        applyRippleForeground(line);
        line.setFocusable(true);
        line.setClickable(true);
        FluidMotion.installPressSpring(line, 0.985f);
        line.setOnClickListener(v -> action.run());

        TextView name = label(15f, R.color.piulink_text_primary);
        name.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        name.setText(titleRes);
        name.setMaxLines(1);
        name.setEllipsize(TextUtils.TruncateAt.END);
        line.addView(name, new LayoutParams(0, -2, 1));

        TextView value = null;
        if (showValue) {
            value = label(13.5f, R.color.piulink_text_secondary);
            value.setMaxLines(1);
            value.setEllipsize(TextUtils.TruncateAt.END);
            value.setGravity(Gravity.END);
            LayoutParams valueLp = new LayoutParams(-2, -2);
            valueLp.setMarginStart(dp(12));
            valueLp.setMarginEnd(dp(8));
            line.addView(value, valueLp);
        }

        ImageView arrow = new ImageView(activity);
        arrow.setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        arrow.setImageResource(R.drawable.ic_section_next);
        arrow.setColorFilter(ContextCompat.getColor(activity, R.color.piulink_text_secondary));
        line.addView(arrow, new LayoutParams(dp(13), dp(13)));

        card.addView(line, new LayoutParams(-1, -2));
        if (rowOut != null) {
            rowOut[0] = line;
        }
        if (showBottomDivider) {
            addDivider(card);
        }
        return value;
    }

    private CheckBox addSwitchRow(LinearLayout card, int titleRes, String prefKey,
                                  boolean defaultVal, boolean showBottomDivider, View[] rowOut) {
        LinearLayout line = new LinearLayout(activity);
        line.setOrientation(HORIZONTAL);
        line.setGravity(Gravity.CENTER_VERTICAL);
        line.setMinimumHeight(dp(52));
        line.setPaddingRelative(dp(16), dp(12), dp(16), dp(12));
        applyRippleForeground(line);
        line.setFocusable(true);
        line.setClickable(true);
        FluidMotion.installPressSpring(line, 0.985f);

        TextView name = label(15f, R.color.piulink_text_primary);
        name.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        name.setText(titleRes);
        name.setMaxLines(1);
        name.setEllipsize(TextUtils.TruncateAt.END);
        line.addView(name, new LayoutParams(0, -2, 1));

        CheckBox toggle = new CheckBox(activity);
        toggle.setButtonDrawable(null);
        toggle.setBackgroundResource(R.drawable.bg_ios_capsule_switch);
        toggle.setMinWidth(dp(42));
        toggle.setMinHeight(dp(24));
        toggle.setClickable(false);
        toggle.setFocusable(false);
        toggle.setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        LayoutParams toggleLp = new LayoutParams(dp(42), dp(24));
        toggleLp.setMarginStart(dp(12));
        line.addView(toggle, toggleLp);

        line.setOnClickListener(v -> {
            SharedPreferences store = PreferenceManager.getDefaultSharedPreferences(activity);
            boolean next = !store.getBoolean(prefKey, defaultVal);
            store.edit().putBoolean(prefKey, next).apply();
            refresh(true);
        });

        card.addView(line, new LayoutParams(-1, -2));
        if (rowOut != null) {
            rowOut[0] = line;
        }
        if (showBottomDivider) {
            addDivider(card);
        }
        return toggle;
    }

    private void applyRippleForeground(View view) {
        TypedValue ripple = new TypedValue();
        activity.getTheme().resolveAttribute(android.R.attr.selectableItemBackground, ripple, true);
        if (Build.VERSION.SDK_INT >= 23 && ripple.resourceId != 0) {
            view.setForeground(activity.getDrawable(ripple.resourceId));
        }
    }

    private TextView label(float size, int color) {
        TextView text = new TextView(activity);
        text.setTextSize(size);
        text.setTextColor(ContextCompat.getColor(activity, color));
        return text;
    }

    private LinearLayout column() {
        LinearLayout view = new LinearLayout(activity);
        view.setOrientation(VERTICAL);
        return view;
    }

    @Override protected void onMeasure(int width, int height) {
        boolean wide = MeasureSpec.getSize(width) >= dp(660);
        int count = wide ? 2 : 1;
        if (count != columns) {
            columns = count;
            setOrientation(wide ? HORIZONTAL : VERTICAL);
            leftColumn.setLayoutParams(new LayoutParams(wide ? 0 : -1, -2, wide ? 1 : 0));
            LayoutParams right = new LayoutParams(wide ? 0 : -1, -2, wide ? 1 : 0);
            right.setMarginStart(wide ? dp(22) : 0);
            right.topMargin = wide ? 0 : dp(16);
            rightColumn.setLayoutParams(right);
        }
        super.onMeasure(width, height);
    }

    private int dp(int value) { return Math.round(value * getResources().getDisplayMetrics().density); }
}
