package com.limelight.piulink;

import androidx.core.content.ContextCompat;

import android.app.Activity;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.res.ColorStateList;
import android.graphics.Color;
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
import android.widget.SeekBar;
import android.widget.TextView;

import com.limelight.BuildConfig;
import com.limelight.R;
import com.limelight.preferences.AutoUnlockDialog;
import com.limelight.preferences.LogActivity;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.RendezvousServersDialog;
import com.limelight.preferences.UpdateActivity;
import com.limelight.utils.FluidMotion;
import com.limelight.utils.TailscaleLauncher;

import java.text.NumberFormat;
import java.util.Arrays;
import java.util.function.IntConsumer;

/**
 * Plan B modern IDE glass one-page flat stream settings:
 * - Phone portrait: single-column glass cards + top filter pills (全部 / 画面 / 输入 / 声音)
 * - Tablet landscape (>= 660dp): 2-column Bento grid with inline flat controls
 */
public final class MobileSettingsOverview extends LinearLayout {
    private enum FilterTab {
        ALL(R.string.settings_filter_all),
        DISPLAY(R.string.settings_filter_display),
        INPUT(R.string.settings_filter_input),
        AUDIO(R.string.settings_filter_audio);

        final int labelRes;
        FilterTab(int labelRes) { this.labelRes = labelRes; }
    }

    private static final int BITRATE_MIN_MBPS = 5;
    private static final int BITRATE_MAX_MBPS = 150;
    private static final String[] QUICK_RES_VALUES = {"smart", "1920x1080", "2560x1440", "3840x2160"};
    private static final String[] QUICK_RES_LABELS = {"Smart", "1080p", "2K", "4K"};
    private static final String[] QUICK_FPS_VALUES = {"60", "90", "120"};
    private static final String[] AUDIO_CHANNEL_VALUES = {"2", "51", "71"};
    private static final String[] AUDIO_CHANNEL_LABELS = {"2.0", "5.1", "7.1"};

    private final Activity activity;
    private final HorizontalScrollView filterBarScroll;
    private final Button[] filterButtons = new Button[FilterTab.values().length];
    private FilterTab activeFilter = FilterTab.ALL;

    private final LinearLayout columnsContainer;
    private final LinearLayout leftColumn, rightColumn;

    // Section wrappers for clean one-page filtering
    private final LinearLayout displayGroup, inputGroup, appearanceGroup, audioGroup, toolsGroup;

    // Display & Bitrate inline controls
    private final QualityModeBar modes;
    private final View quality, presetRow;
    private final CheckBox smartDisplaySwitch;
    private final View smartDisplayRow;
    private final CheckBox autoBitrateSwitch;
    private final View autoBitrateRow;
    private final SeekBar bitrateSlider;
    private final TextView bitrateSliderValue;
    private final Button[] quickResChips = new Button[QUICK_RES_VALUES.length];
    private final Button[] quickFpsChips = new Button[QUICK_FPS_VALUES.length];
    private Button customFpsChip;
    private final LinearLayout resWrap;
    private final TextView resLabel;
    private final HorizontalScrollView resScroll;
    private final LinearLayout fpsWrap;
    private final TextView fpsLabel;
    private final LinearLayout fpsTrack;
    private final TextView bitrate, resChip, fpsChip;
    private boolean updatingSlider;
    private boolean resStacked;
    private boolean fpsStacked;
    private int currentColumnGap;

    // Input inline controls
    private final Button touchTrackpadBtn, touchDirectBtn;
    private final CheckBox localCursorSwitch;
    private final View localCursorRow;

    // Appearance inline theme controls
    private final Button themeDarkBtn, themeLightBtn;

    // Audio inline controls
    private final Button[] audioChannelBtns = new Button[AUDIO_CHANNEL_VALUES.length];
    private final CheckBox hostAudioSwitch;
    private final View hostAudioRow;

    // Detail values & switches
    private final TextView codecValue, touchValue, soundValue, hwPadValue,
            gamepadValue, hostValue, themeValue, autoUnlockValue, rendezvousValue, versionValue;
    private final CheckBox perfSwitch, pipSwitch;
    private final View perfRow, pipRow;
    private final String[] modeValues;
    private int columns;

    public MobileSettingsOverview(Activity activity, IntConsumer open, View[] sections) {
        super(activity);
        this.activity = activity;
        setOrientation(VERTICAL);
        setGravity(Gravity.TOP);
        setPadding(0, 0, 0, dp(24));

        // Top Filter Pills (全部 / 画面 / 输入 / 声音) for phone portrait single-column browsing
        android.util.DisplayMetrics dm = getResources().getDisplayMetrics();
        float density = dm.density > 0f ? dm.density : 1f;
        boolean shortLandscape = (dm.heightPixels / density) < 500f && dm.widthPixels > dm.heightPixels;
        filterBarScroll = new HorizontalScrollView(activity);
        filterBarScroll.setHorizontalScrollBarEnabled(false);
        filterBarScroll.setClipToPadding(false);
        filterBarScroll.setPadding(0, dp(2), 0, dp(shortLandscape ? 8 : 14));
        LinearLayout filterRow = new LinearLayout(activity);
        filterRow.setOrientation(HORIZONTAL);
        filterRow.setGravity(Gravity.CENTER_VERTICAL);
        FilterTab[] tabs = FilterTab.values();
        int pillHeightDp = shortLandscape ? 32 : 36;
        for (int i = 0; i < tabs.length; i++) {
            final FilterTab tab = tabs[i];
            Button pill = createPillButton(activity.getString(tab.labelRes), 13.5f, pillHeightDp, 16);
            pill.setOnClickListener(v -> {
                if (activeFilter != tab) {
                    activeFilter = tab;
                    applyFilterVisibility();
                    updateFilterPills();
                }
            });
            LayoutParams lp = new LayoutParams(-2, -2);
            if (i > 0) lp.setMarginStart(dp(8));
            filterRow.addView(pill, lp);
            filterButtons[i] = pill;
        }
        filterBarScroll.addView(filterRow);
        addView(filterBarScroll, new LayoutParams(-1, -2));

        // Responsive 1-col / 2-col Bento container
        columnsContainer = new LinearLayout(activity);
        columnsContainer.setOrientation(VERTICAL);
        leftColumn = column();
        rightColumn = column();
        columnsContainer.addView(leftColumn);
        columnsContainer.addView(rightColumn);
        addView(columnsContainer, new LayoutParams(-1, -2));

        // 1. 画面与编码 (Display & Codec)
        displayGroup = column();
        leftColumn.addView(displayGroup, new LayoutParams(-1, -2));
        addSectionHeading(displayGroup, R.string.settings_group_display, true);
        LinearLayout studioCard = (LinearLayout) activity.getLayoutInflater()
                .inflate(R.layout.settings_quality_card, displayGroup, false);
        displayGroup.addView(studioCard);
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

        // Inline Smart Super Display switch (matches master_4 & master_5)
        addDivider(studioCard);
        View[] smartRowOut = new View[1];
        smartDisplaySwitch = addSwitchRow(studioCard, R.string.settings_quick_smart_display,
                "checkbox_smart_display", true, true, smartRowOut);
        smartDisplayRow = smartRowOut[0];

        // Inline Resolution row (自适应 / 1080p / 2K / 4K)
        resWrap = new LinearLayout(activity);
        resWrap.setOrientation(HORIZONTAL);
        resWrap.setGravity(Gravity.CENTER_VERTICAL);
        resWrap.setPaddingRelative(dp(16), dp(10), dp(16), dp(10));
        resLabel = label(14.5f, R.color.piulink_text_primary);
        resLabel.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        resLabel.setText(R.string.settings_quick_resolution);
        resWrap.addView(resLabel, new LayoutParams(0, -2, 1));
        resScroll = new HorizontalScrollView(activity);
        resScroll.setHorizontalScrollBarEnabled(false);
        LinearLayout resTrack = createSegmentTrack();
        for (int i = 0; i < QUICK_RES_VALUES.length; i++) {
            final String val = QUICK_RES_VALUES[i];
            String labelText = "smart".equals(val)
                    ? activity.getString(R.string.settings_chip_smart_res)
                    : QUICK_RES_LABELS[i];
            Button chip = createSegmentButton(labelText);
            chip.setOnClickListener(v -> {
                SharedPreferences.Editor ed = PreferenceManager.getDefaultSharedPreferences(activity).edit();
                if ("smart".equals(val)) {
                    ed.putBoolean("checkbox_smart_display", true);
                } else {
                    ed.putBoolean("checkbox_smart_display", false);
                    ed.putString("list_resolution", val);
                }
                ed.apply();
                refresh(true);
            });
            resTrack.addView(chip, new LayoutParams(-2, -2));
            quickResChips[i] = chip;
        }
        resScroll.addView(resTrack);
        resWrap.addView(resScroll, new LayoutParams(-2, -2));
        studioCard.addView(resWrap, new LayoutParams(-1, -2));
        addDivider(studioCard);

        // Inline Frame Rate row (60 / 90 / 120)
        fpsWrap = new LinearLayout(activity);
        fpsWrap.setOrientation(HORIZONTAL);
        fpsWrap.setGravity(Gravity.CENTER_VERTICAL);
        fpsWrap.setPaddingRelative(dp(16), dp(10), dp(16), dp(10));
        fpsLabel = label(14.5f, R.color.piulink_text_primary);
        fpsLabel.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        fpsLabel.setText(R.string.settings_quick_fps);
        fpsWrap.addView(fpsLabel, new LayoutParams(0, -2, 1));
        fpsTrack = createSegmentTrack();
        for (int i = 0; i < QUICK_FPS_VALUES.length; i++) {
            final String fpsVal = QUICK_FPS_VALUES[i];
            Button chip = createSegmentButton(fpsVal);
            chip.setOnClickListener(v -> {
                PreferenceManager.getDefaultSharedPreferences(activity).edit()
                        .putString("list_fps", fpsVal).apply();
                refresh(true);
            });
            fpsTrack.addView(chip, new LayoutParams(-2, -2));
            quickFpsChips[i] = chip;
        }
        fpsWrap.addView(fpsTrack, new LayoutParams(-2, -2));
        customFpsChip = createSegmentButton(activity.getString(R.string.settings_custom_fps));
        customFpsChip.setOnClickListener(v -> showCustomFpsDialog());
        fpsTrack.addView(customFpsChip, new LayoutParams(-2, -2));
        studioCard.addView(fpsWrap, new LayoutParams(-1, -2));
        addDivider(studioCard);

        // Inline Auto Bitrate switch + Glacier Bitrate Slider (matches master_4 & master_5)
        View[] autoBitrateRowOut = new View[1];
        autoBitrateSwitch = addSwitchRow(studioCard, R.string.settings_quick_bitrate_auto,
                "checkbox_auto_bitrate", true, false, autoBitrateRowOut);
        autoBitrateRow = autoBitrateRowOut[0];

        modeValues = getResources().getStringArray(R.array.auto_bitrate_mode_values);
        String[] names = getResources().getStringArray(R.array.auto_bitrate_mode_names);
        for (int i = 0; i < modeValues.length; i++) {
            Button choice = new Button(activity);
            String value = modeValues[i];
            choice.setText(names[i]);
            choice.setTextSize(13f);
            choice.setAllCaps(false);
            choice.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
            choice.setMinWidth(0);
            choice.setMinimumWidth(0);
            choice.setMinimumHeight(dp(36));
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

        // Move presetRow below autoBitrateSwitch for clean visual hierarchy
        if (presetRow.getParent() == studioCard) {
            studioCard.removeView(presetRow);
            LayoutParams presetLp = new LayoutParams(-1, -2);
            presetLp.bottomMargin = dp(6);
            studioCard.addView(presetRow, presetLp);
        }

        // Glacier Bitrate Slider row (5..150 Mbps + live value label)
        LinearLayout sliderRow = new LinearLayout(activity);
        sliderRow.setOrientation(HORIZONTAL);
        sliderRow.setGravity(Gravity.CENTER_VERTICAL);
        sliderRow.setPaddingRelative(dp(16), dp(2), dp(16), dp(8));
        bitrateSlider = new SeekBar(activity);
        bitrateSlider.setMax(BITRATE_MAX_MBPS - BITRATE_MIN_MBPS);
        int accentTint = ContextCompat.getColor(activity, R.color.piulink_blue);
        int trackTint = ContextCompat.getColor(activity, R.color.airbuddy_mode_track);
        bitrateSlider.setProgressTintList(ColorStateList.valueOf(accentTint));
        bitrateSlider.setProgressBackgroundTintList(ColorStateList.valueOf(trackTint));
        bitrateSlider.setThumbTintList(ColorStateList.valueOf(Color.WHITE));
        bitrateSlider.setSplitTrack(false);
        bitrateSliderValue = label(13f, R.color.piulink_text_secondary);
        bitrateSliderValue.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        bitrateSliderValue.setMinWidth(dp(64));
        bitrateSliderValue.setGravity(Gravity.END);
        bitrateSlider.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override
            public void onProgressChanged(SeekBar seekBar, int progress, boolean fromUser) {
                int mbps = BITRATE_MIN_MBPS + progress;
                bitrateSliderValue.setText(mbps + " Mbps");
                if (fromUser && !updatingSlider) {
                    PreferenceManager.getDefaultSharedPreferences(activity).edit()
                            .putBoolean("checkbox_auto_bitrate", false)
                            .putInt("seekbar_bitrate_kbps", mbps * 1000)
                            .apply();
                }
            }

            @Override
            public void onStartTrackingTouch(SeekBar seekBar) { }

            @Override
            public void onStopTrackingTouch(SeekBar seekBar) {
                refresh(true);
            }
        });
        sliderRow.addView(bitrateSlider, new LayoutParams(0, -2, 1f));
        LayoutParams valLp = new LayoutParams(-2, -2);
        valLp.setMarginStart(dp(10));
        sliderRow.addView(bitrateSliderValue, valLp);
        studioCard.addView(sliderRow, new LayoutParams(-1, -2));

        // Video codec & advanced picture card directly under studioCard
        LinearLayout displayCard = createGroupCard(displayGroup);
        ((LayoutParams) displayCard.getLayoutParams()).topMargin = dp(10);
        codecValue = addSectionRow(displayCard, R.string.settings_row_codec_advanced, 7, false, open, sections);

        // 2. 触控与键盘 (Touch & Keyboard)
        inputGroup = column();
        leftColumn.addView(inputGroup, new LayoutParams(-1, -2));
        addSectionHeading(inputGroup, R.string.settings_group_input, false);
        LinearLayout inputCard = createGroupCard(inputGroup);

        // Inline Touch Mode segmented control (触控板 / 直触)
        LinearLayout touchSegWrap = new LinearLayout(activity);
        touchSegWrap.setOrientation(HORIZONTAL);
        touchSegWrap.setGravity(Gravity.CENTER_VERTICAL);
        touchSegWrap.setPaddingRelative(dp(16), dp(12), dp(16), dp(12));
        TextView touchSegLabel = label(14.5f, R.color.piulink_text_primary);
        touchSegLabel.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        touchSegLabel.setText(R.string.stream_touch_mode);
        touchSegWrap.addView(touchSegLabel, new LayoutParams(0, -2, 1));
        LinearLayout touchTrack = createSegmentTrack();
        touchTrackpadBtn = createSegmentButton(activity.getString(R.string.settings_touch_trackpad));
        touchDirectBtn = createSegmentButton(activity.getString(R.string.settings_touch_direct));
        touchTrackpadBtn.setOnClickListener(v -> {
            PreferenceManager.getDefaultSharedPreferences(activity).edit()
                    .putBoolean("checkbox_touchscreen_trackpad", true).apply();
            refresh(true);
        });
        touchDirectBtn.setOnClickListener(v -> {
            PreferenceManager.getDefaultSharedPreferences(activity).edit()
                    .putBoolean("checkbox_touchscreen_trackpad", false).apply();
            refresh(true);
        });
        touchTrack.addView(touchTrackpadBtn, new LayoutParams(-2, -2));
        touchTrack.addView(touchDirectBtn, new LayoutParams(-2, -2));
        touchSegWrap.addView(touchTrack, new LayoutParams(-2, -2));
        inputCard.addView(touchSegWrap, new LayoutParams(-1, -2));
        addDivider(inputCard);

        View[] cursorRowOut = new View[1];
        localCursorSwitch = addSwitchRow(inputCard, R.string.title_checkbox_local_cursor,
                "checkbox_local_cursor", true, true, cursorRowOut);
        localCursorRow = cursorRowOut[0];
        touchValue = addSectionRow(inputCard, R.string.settings_row_touch_pointer, 3, true, open, sections);
        addActionRow(inputCard, R.string.settings_row_shortcuts_mapping, false, false,
                () -> new KeyMappingEditor(activity).show());

        // 3. 外观与体验 (Appearance & Experience)
        appearanceGroup = column();
        leftColumn.addView(appearanceGroup, new LayoutParams(-1, -2));
        addSectionHeading(appearanceGroup, R.string.settings_group_appearance, false);
        LinearLayout appearanceCard = createGroupCard(appearanceGroup);

        // Inline Dark / Light theme segmented toggle (1-tap switch without sub-page)
        LinearLayout themeSegWrap = new LinearLayout(activity);
        themeSegWrap.setOrientation(HORIZONTAL);
        themeSegWrap.setGravity(Gravity.CENTER_VERTICAL);
        themeSegWrap.setPaddingRelative(dp(16), dp(12), dp(16), dp(12));
        TextView themeSegLabel = label(14.5f, R.color.piulink_text_primary);
        themeSegLabel.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        themeSegLabel.setText(R.string.display_theme);
        themeSegWrap.addView(themeSegLabel, new LayoutParams(0, -2, 1));
        LinearLayout themeTrack = createSegmentTrack();
        themeDarkBtn = createSegmentButton(activity.getString(R.string.settings_quick_theme_dark));
        themeLightBtn = createSegmentButton(activity.getString(R.string.settings_quick_theme_light));
        themeDarkBtn.setOnClickListener(v -> applyThemeChoice("dark"));
        themeLightBtn.setOnClickListener(v -> applyThemeChoice("light"));
        themeTrack.addView(themeDarkBtn, new LayoutParams(-2, -2));
        themeTrack.addView(themeLightBtn, new LayoutParams(-2, -2));
        themeSegWrap.addView(themeTrack, new LayoutParams(-2, -2));
        appearanceCard.addView(themeSegWrap, new LayoutParams(-1, -2));
        addDivider(appearanceCard);

        themeValue = addSectionRow(appearanceCard, R.string.settings_row_appearance_theme, 6, true, open, sections);
        View[] perfRowOut = new View[1];
        perfSwitch = addSwitchRow(appearanceCard, R.string.settings_row_perf_overlay,
                "checkbox_enable_perf_overlay", false, true, perfRowOut);
        perfRow = perfRowOut[0];
        View[] pipRowOut = new View[1];
        pipSwitch = addSwitchRow(appearanceCard, R.string.settings_row_pip,
                "checkbox_enable_pip", true, false, pipRowOut);
        pipRow = pipRowOut[0];

        // 4. 声音与手柄 (Audio & Controllers)
        audioGroup = column();
        rightColumn.addView(audioGroup, new LayoutParams(-1, -2));
        addSectionHeading(audioGroup, R.string.settings_group_audio_gamepad, true);
        LinearLayout audioGamepadCard = createGroupCard(audioGroup);

        // Inline Audio Channels segmented selector (2.0 / 5.1 / 7.1)
        LinearLayout audioSegWrap = new LinearLayout(activity);
        audioSegWrap.setOrientation(HORIZONTAL);
        audioSegWrap.setGravity(Gravity.CENTER_VERTICAL);
        audioSegWrap.setPaddingRelative(dp(16), dp(12), dp(16), dp(12));
        TextView audioSegLabel = label(14.5f, R.color.piulink_text_primary);
        audioSegLabel.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        audioSegLabel.setText(R.string.settings_row_sound_channels);
        audioSegWrap.addView(audioSegLabel, new LayoutParams(0, -2, 1));
        LinearLayout audioTrack = createSegmentTrack();
        for (int i = 0; i < AUDIO_CHANNEL_VALUES.length; i++) {
            final String channelVal = AUDIO_CHANNEL_VALUES[i];
            Button btn = createSegmentButton(AUDIO_CHANNEL_LABELS[i]);
            btn.setOnClickListener(v -> {
                PreferenceManager.getDefaultSharedPreferences(activity).edit()
                        .putString("list_audio_config", channelVal).apply();
                refresh(true);
            });
            audioTrack.addView(btn, new LayoutParams(-2, -2));
            audioChannelBtns[i] = btn;
        }
        audioSegWrap.addView(audioTrack, new LayoutParams(-2, -2));
        audioGamepadCard.addView(audioSegWrap, new LayoutParams(-1, -2));
        addDivider(audioGamepadCard);

        View[] hostAudioRowOut = new View[1];
        hostAudioSwitch = addSwitchRow(audioGamepadCard, R.string.settings_quick_host_audio,
                "checkbox_host_audio", false, true, hostAudioRowOut);
        hostAudioRow = hostAudioRowOut[0];

        soundValue = addSectionRow(audioGamepadCard, R.string.settings_row_sound_channels, 1, true, open, sections);
        hwPadValue = addSectionRow(audioGamepadCard, R.string.settings_row_external_gamepad, 2, true, open, sections);
        gamepadValue = addSectionRow(audioGamepadCard, R.string.settings_row_virtual_gamepad, 4, true, open, sections);
        hostValue = addSectionRow(audioGamepadCard, R.string.settings_row_host_options, 5, false, open, sections);

        // 5. 工具与帮助 (Tools & Help)
        toolsGroup = column();
        rightColumn.addView(toolsGroup, new LayoutParams(-1, -2));
        addSectionHeading(toolsGroup, R.string.settings_group_tools, false);
        LinearLayout toolsCard = createGroupCard(toolsGroup);
        autoUnlockValue = addActionRow(toolsCard, R.string.settings_auto_unlock_title, true, true,
                () -> AutoUnlockDialog.showForSavedHosts(activity, () -> refresh(false)));
        rendezvousValue = addActionRow(toolsCard, R.string.title_rendezvous_servers, true, true,
                () -> RendezvousServersDialog.show(activity, () -> refresh(false)));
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

        updateFilterPills();
        applyFilterVisibility();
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
        boolean smart = store.getBoolean("checkbox_smart_display", true);
        if (resChip != null) {
            resChip.setText(smart ? activity.getString(R.string.settings_chip_smart_res)
                    : prefs.width + " × " + prefs.height);
        }
        if (fpsChip != null) {
            fpsChip.setText(prefs.fps + " FPS");
        }
        String mode = prefs.autoBitrate ? current : activity.getString(R.string.settings_quality_fixed) + " · " + current;
        quality.setContentDescription(activity.getString(R.string.settings_quality) + " · " + mode);

        smartDisplaySwitch.setChecked(smart);
        smartDisplayRow.setContentDescription(activity.getString(R.string.settings_quick_smart_display) + " · "
                + activity.getString(smart ? R.string.settings_on_state : R.string.settings_off_state));

        autoBitrateSwitch.setChecked(prefs.autoBitrate);
        autoBitrateRow.setContentDescription(activity.getString(R.string.settings_quick_bitrate_auto) + " · "
                + activity.getString(prefs.autoBitrate ? R.string.settings_on_state : R.string.settings_off_state));

        presetRow.setVisibility(prefs.autoBitrate ? VISIBLE : GONE);
        modes.setVisibility(prefs.autoBitrate ? VISIBLE : GONE);

        int selectedMode = Arrays.asList(modeValues).indexOf(prefs.autoBitrateMode);
        modes.select(selectedMode >= 0 ? selectedMode : Arrays.asList(modeValues).indexOf("balanced"), animate);

        int currentMbps = Math.max(BITRATE_MIN_MBPS, Math.min(BITRATE_MAX_MBPS, Math.round(prefs.bitrate / 1000f)));
        updatingSlider = true;
        bitrateSlider.setProgress(currentMbps - BITRATE_MIN_MBPS);
        bitrateSliderValue.setText(currentMbps + " Mbps");
        updatingSlider = false;

        String currentRes = prefs.width + "x" + prefs.height;
        for (int i = 0; i < QUICK_RES_VALUES.length; i++) {
            boolean active = "smart".equals(QUICK_RES_VALUES[i]) ? smart : (!smart && QUICK_RES_VALUES[i].equals(currentRes));
            styleSegmentState(quickResChips[i], active);
        }
        String currentFps = Integer.toString(prefs.fps);
        boolean presetFps = false;
        for (int i = 0; i < QUICK_FPS_VALUES.length; i++) {
            boolean active = QUICK_FPS_VALUES[i].equals(currentFps);
            styleSegmentState(quickFpsChips[i], active);
            if (active) presetFps = true;
        }
        if (customFpsChip != null) {
            styleSegmentState(customFpsChip, !presetFps);
            customFpsChip.setText(presetFps ? activity.getString(R.string.settings_custom_fps) : currentFps);
        }

        styleSegmentState(touchTrackpadBtn, prefs.touchscreenTrackpad);
        styleSegmentState(touchDirectBtn, !prefs.touchscreenTrackpad);

        boolean cursorOn = store.getBoolean("checkbox_local_cursor", true);
        localCursorSwitch.setChecked(cursorOn);
        localCursorRow.setContentDescription(activity.getString(R.string.title_checkbox_local_cursor) + " · "
                + activity.getString(cursorOn ? R.string.settings_on_state : R.string.settings_off_state));

        String currentAudio = store.getString("list_audio_config", "2");
        for (int i = 0; i < AUDIO_CHANNEL_VALUES.length; i++) {
            styleSegmentState(audioChannelBtns[i], AUDIO_CHANNEL_VALUES[i].equals(currentAudio));
        }
        boolean hostAudioOn = store.getBoolean("checkbox_host_audio", false);
        hostAudioSwitch.setChecked(hostAudioOn);
        hostAudioRow.setContentDescription(activity.getString(R.string.settings_quick_host_audio) + " · "
                + activity.getString(hostAudioOn ? R.string.settings_on_state : R.string.settings_off_state));

        String rawCodec = store.getString("video_format", "auto");
        codecValue.setText(MobileSettingsSection.ADVANCED.option(activity, rawCodec, activity.getText(R.string.detail_auto)));
        touchValue.setText(prefs.touchscreenTrackpad ? R.string.settings_touch_trackpad : R.string.settings_touch_direct);
        soundValue.setText(PreferenceConfiguration.getAudioConfigurationLabel(activity));
        hwPadValue.setText(prefs.multiController ? R.string.detail_separate_pads : R.string.detail_one_pad);
        gamepadValue.setText(prefs.onscreenController ? R.string.settings_on_state : R.string.settings_off_state);
        hostValue.setText(prefs.playHostAudio ? R.string.detail_both_devices : R.string.detail_client_only);

        String rawTheme = store.getString("display_theme", "dark");
        styleSegmentState(themeDarkBtn, !"light".equals(rawTheme));
        styleSegmentState(themeLightBtn, "light".equals(rawTheme));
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

        if (autoUnlockValue != null) {
            autoUnlockValue.setText(AutoUnlockDialog.shortSummary(activity));
        }
        if (rendezvousValue != null) {
            rendezvousValue.setText(RendezvousServersDialog.shortSummary(activity));
        }
        if (versionValue != null) {
            versionValue.setText("v" + BuildConfig.VERSION_NAME);
        }
        updateFilterPills();
    }

    private void applyThemeChoice(String target) {
        SharedPreferences store = PreferenceManager.getDefaultSharedPreferences(activity);
        if (target.equals(store.getString("display_theme", "dark"))) {
            return;
        }
        store.edit().putString("display_theme", target).apply();
        activity.recreate();
    }

    private void updateFilterPills() {
        FilterTab[] tabs = FilterTab.values();
        for (int i = 0; i < tabs.length; i++) {
            stylePillButton(filterButtons[i], tabs[i] == activeFilter);
        }
    }

    private void applyFilterVisibility() {
        boolean all = activeFilter == FilterTab.ALL;
        displayGroup.setVisibility(all || activeFilter == FilterTab.DISPLAY ? VISIBLE : GONE);
        appearanceGroup.setVisibility(all || activeFilter == FilterTab.DISPLAY ? VISIBLE : GONE);
        inputGroup.setVisibility(all || activeFilter == FilterTab.INPUT ? VISIBLE : GONE);
        audioGroup.setVisibility(all || activeFilter == FilterTab.AUDIO ? VISIBLE : GONE);
        toolsGroup.setVisibility(all ? VISIBLE : GONE);

        boolean leftAny = hasVisibleChild(leftColumn);
        boolean rightAny = hasVisibleChild(rightColumn);
        leftColumn.setVisibility(leftAny ? VISIBLE : GONE);
        rightColumn.setVisibility(rightAny ? VISIBLE : GONE);
        if (columns == 2 && rightColumn.getLayoutParams() instanceof LayoutParams) {
            LayoutParams rightLp = (LayoutParams) rightColumn.getLayoutParams();
            int desiredStart = leftAny ? currentColumnGap : 0;
            if (rightLp.getMarginStart() != desiredStart) {
                rightLp.setMarginStart(desiredStart);
                rightColumn.setLayoutParams(rightLp);
            }
        }
    }

    private static boolean hasVisibleChild(LinearLayout col) {
        for (int i = 0; i < col.getChildCount(); i++) {
            if (col.getChildAt(i).getVisibility() == VISIBLE) {
                return true;
            }
        }
        return false;
    }

    private Button createPillButton(String text, float textSizeSp, int minHeightDp, int padHorizontalDp) {
        Button chip = new Button(activity);
        chip.setText(text);
        chip.setAllCaps(false);
        chip.setTextSize(TypedValue.COMPLEX_UNIT_SP, textSizeSp);
        chip.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        chip.setMinWidth(0);
        chip.setMinimumWidth(0);
        chip.setMinHeight(dp(minHeightDp));
        chip.setMinimumHeight(dp(minHeightDp));
        chip.setPadding(dp(padHorizontalDp), 0, dp(padHorizontalDp), 0);
        chip.setStateListAnimator(null);
        FluidMotion.installPressSpring(chip);
        return chip;
    }

    private void stylePillButton(Button chip, boolean active) {
        float density = getResources().getDisplayMetrics().density;
        GradientDrawable bg = new GradientDrawable();
        bg.setCornerRadius(999 * density);
        if (active) {
            bg.setColor(ContextCompat.getColor(activity, R.color.piulink_blue));
        } else {
            bg.setColor(ContextCompat.getColor(activity, R.color.plan_b_surface_control));
            bg.setStroke(Math.max(1, Math.round(density)), ContextCompat.getColor(activity, R.color.plan_b_rim_l1));
        }
        chip.setBackground(bg);
        chip.setTextColor(ContextCompat.getColor(activity, active ? R.color.piulink_on_accent : R.color.piulink_text_primary));
    }

    private LinearLayout createSegmentTrack() {
        float density = getResources().getDisplayMetrics().density;
        LinearLayout track = new LinearLayout(activity);
        track.setOrientation(HORIZONTAL);
        track.setPadding(dp(3), dp(3), dp(3), dp(3));
        GradientDrawable bg = new GradientDrawable();
        bg.setCornerRadius(999 * density);
        bg.setColor(ContextCompat.getColor(activity, R.color.airbuddy_mode_track));
        bg.setStroke(Math.max(1, Math.round(density)), ContextCompat.getColor(activity, R.color.plan_b_border_hairline));
        track.setBackground(bg);
        return track;
    }

    private Button createSegmentButton(String text) {
        Button btn = new Button(activity);
        btn.setText(text);
        btn.setAllCaps(false);
        btn.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        btn.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        btn.setMinWidth(0);
        btn.setMinimumWidth(0);
        btn.setMinHeight(dp(30));
        btn.setMinimumHeight(dp(30));
        btn.setPadding(dp(12), 0, dp(12), 0);
        btn.setStateListAnimator(null);
        FluidMotion.installPressSpring(btn, 0.96f);
        return btn;
    }

    private void styleSegmentState(Button btn, boolean selected) {
        float density = getResources().getDisplayMetrics().density;
        if (selected) {
            GradientDrawable bg = new GradientDrawable();
            bg.setCornerRadius(999 * density);
            bg.setColor(ContextCompat.getColor(activity, R.color.piulink_blue));
            btn.setBackground(bg);
            btn.setTextColor(ContextCompat.getColor(activity, R.color.piulink_on_accent));
        } else {
            btn.setBackgroundColor(android.graphics.Color.TRANSPARENT);
            btn.setTextColor(ContextCompat.getColor(activity, R.color.piulink_text_secondary));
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
        line.setMinimumHeight(dp(50));
        line.setPaddingRelative(dp(16), dp(11), dp(16), dp(11));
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
        line.setMinimumHeight(dp(50));
        line.setPaddingRelative(dp(16), dp(11), dp(16), dp(11));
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
        toggle.setMinHeight(dp(22));
        toggle.setClickable(false);
        toggle.setFocusable(false);
        toggle.setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        LayoutParams toggleLp = new LayoutParams(dp(42), dp(22));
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
        int measuredWidth = MeasureSpec.getSize(width);
        boolean wide = measuredWidth >= dp(720);
        int count = wide ? 2 : 1;
        int columnGap = measuredWidth >= dp(840) ? dp(20) : dp(16);
        if (count != columns || (wide && columnGap != currentColumnGap)) {
            columns = count;
            currentColumnGap = columnGap;
            columnsContainer.setOrientation(wide ? HORIZONTAL : VERTICAL);
            if (wide) {
                // Balanced 2-col Bento: left=[display, appearance], right=[input, audio, tools]
                reparentGroup(inputGroup, rightColumn, 0);
                setGroupHeadingTopMargin(inputGroup, dp(2));
                setGroupHeadingTopMargin(audioGroup, dp(16));
            } else {
                // Natural 1-col order: display -> input -> appearance -> audio -> tools
                reparentGroup(inputGroup, leftColumn, 1);
                setGroupHeadingTopMargin(inputGroup, dp(16));
                setGroupHeadingTopMargin(audioGroup, dp(2));
            }
            leftColumn.setLayoutParams(new LayoutParams(wide ? 0 : -1, -2, wide ? 1 : 0));
            LayoutParams right = new LayoutParams(wide ? 0 : -1, -2, wide ? 1 : 0);
            right.setMarginStart(wide && hasVisibleChild(leftColumn) ? columnGap : 0);
            right.topMargin = wide ? 0 : dp(16);
            rightColumn.setLayoutParams(right);

            // Keep filter pills available on both phone portrait and tablet Bento (matches master_4 & master_5)
            filterBarScroll.setVisibility(VISIBLE);
            applyFilterVisibility();
        }
        if (measuredWidth > 0) {
            int colWidth = wide ? Math.max(0, (measuredWidth - columnGap) / 2) : measuredWidth;
            boolean wantResStacked = colWidth < dp(390);
            if (wantResStacked != resStacked) {
                resStacked = wantResStacked;
                applyInlineRowOrientation(resWrap, resLabel, resScroll, resStacked);
            }
            boolean wantFpsStacked = colWidth < dp(350);
            if (wantFpsStacked != fpsStacked) {
                fpsStacked = wantFpsStacked;
                applyInlineRowOrientation(fpsWrap, fpsLabel, fpsTrack, fpsStacked);
            }
        }
        super.onMeasure(width, height);
    }

    private void reparentGroup(LinearLayout group, LinearLayout target, int index) {
        if (group.getParent() == target && target.indexOfChild(group) == index) {
            return;
        }
        if (group.getParent() instanceof android.view.ViewGroup) {
            ((android.view.ViewGroup) group.getParent()).removeView(group);
        }
        target.addView(group, Math.min(index, target.getChildCount()), new LayoutParams(-1, -2));
    }

    private static void setGroupHeadingTopMargin(LinearLayout group, int topMarginPx) {
        if (group.getChildCount() > 0 && group.getChildAt(0).getLayoutParams() instanceof LayoutParams) {
            LayoutParams lp = (LayoutParams) group.getChildAt(0).getLayoutParams();
            if (lp.topMargin != topMarginPx) {
                lp.topMargin = topMarginPx;
                group.getChildAt(0).setLayoutParams(lp);
            }
        }
    }

    private void applyInlineRowOrientation(LinearLayout wrap, TextView labelView, View trackView, boolean stacked) {
        wrap.setOrientation(stacked ? VERTICAL : HORIZONTAL);
        wrap.setGravity(stacked ? Gravity.START : Gravity.CENTER_VERTICAL);
        labelView.setLayoutParams(stacked ? new LayoutParams(-1, -2) : new LayoutParams(0, -2, 1f));
        LayoutParams trackLp = new LayoutParams(-2, -2);
        trackLp.topMargin = stacked ? dp(6) : 0;
        trackView.setLayoutParams(trackLp);
    }

    private void showCustomFpsDialog() {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(activity);
        PreferenceConfiguration current = PreferenceConfiguration.readPreferences(activity);
        android.widget.EditText input = new android.widget.EditText(activity);
        input.setSingleLine(true);
        input.setInputType(android.text.InputType.TYPE_CLASS_NUMBER);
        input.setFilters(new android.text.InputFilter[]{
                new android.text.InputFilter.LengthFilter(3)});
        input.setHint(R.string.settings_custom_fps_hint);
        input.setText(Integer.toString(current.fps));
        input.setSelection(input.getText().length());
        android.widget.FrameLayout wrapper = new android.widget.FrameLayout(activity);
        int padH = dp(20);
        wrapper.setPadding(padH, dp(8), padH, 0);
        wrapper.addView(input, new android.widget.FrameLayout.LayoutParams(
                android.widget.FrameLayout.LayoutParams.MATCH_PARENT,
                android.widget.FrameLayout.LayoutParams.WRAP_CONTENT));
        com.limelight.utils.TouchDialog builder = new com.limelight.utils.TouchDialog(activity)
                .setTitle(R.string.settings_custom_fps_title);
        builder.setView(wrapper);
        builder.setNegativeButton(android.R.string.cancel, null);
        builder.setPositiveButton(android.R.string.ok, (dialog, which) -> {
            int fps;
            try {
                fps = Integer.parseInt(input.getText().toString().trim());
            } catch (NumberFormatException e) {
                fps = -1;
            }
            if (fps < 15 || fps > 240) {
                android.widget.Toast.makeText(activity, R.string.settings_custom_fps_invalid,
                        android.widget.Toast.LENGTH_SHORT).show();
                return;
            }
            prefs.edit().putString("list_fps", Integer.toString(fps)).apply();
            PreferenceConfiguration.noteDisplaySettingsChanged(activity);
            refresh(true);
        });
        builder.show();
    }

    private int dp(int value) { return Math.round(value * getResources().getDisplayMetrics().density); }
}
