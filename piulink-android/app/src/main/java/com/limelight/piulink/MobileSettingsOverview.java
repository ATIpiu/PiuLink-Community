package com.limelight.piulink;

import androidx.core.content.ContextCompat;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.content.res.ColorStateList;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.net.Uri;
import android.os.Build;
import android.preference.PreferenceManager;
import android.provider.Settings;
import android.text.TextUtils;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.HorizontalScrollView;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.SeekBar;
import android.widget.TextView;
import android.widget.Toast;

import com.limelight.BuildConfig;
import com.limelight.HudPreferences;
import com.limelight.KeyInterceptorService;
import com.limelight.R;
import com.limelight.preferences.AutoUnlockDialog;
import com.limelight.preferences.LogActivity;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.RendezvousServersDialog;
import com.limelight.preferences.UpdateActivity;
import com.limelight.utils.FluidMotion;
import com.limelight.utils.TouchDialog;
import com.limelight.utils.TailscaleLauncher;

import java.text.NumberFormat;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.function.IntConsumer;

/**
 * V6.6 mobile stream settings:
 * - Clean 4-tab structure: 画面 | 操控 | 音频 | 连接
 * - Single-row Resolution & FPS pickers (+ 更多), grouped 16dp cards, responsive 1-col / 2-col Bento
 */
public final class MobileSettingsOverview extends LinearLayout {
    private enum FilterTab {
        DISPLAY(R.string.settings_filter_display, R.string.settings_scope_hint_display),
        INPUT(R.string.settings_filter_input, R.string.settings_scope_hint_input),
        AUDIO(R.string.settings_filter_audio, R.string.settings_scope_hint_audio),
        APPEARANCE(R.string.settings_filter_appearance, R.string.settings_scope_hint_appearance),
        CONNECT(R.string.settings_filter_connect, R.string.settings_scope_hint_connect);

        final int labelRes;
        final int hintRes;
        FilterTab(int labelRes, int hintRes) {
            this.labelRes = labelRes;
            this.hintRes = hintRes;
        }
    }

    private static final int BITRATE_MIN_KBPS = 500;
    private static final int BITRATE_MAX_KBPS = 150000;
    private static final int BITRATE_STEP_KBPS = 500;
    private static final String[] QUICK_RES_VALUES = {"smart", "1920x1080", "2560x1440", "3840x2160"};
    private static final String[] QUICK_RES_LABELS = {"Smart", "1080p", "2K", "4K"};
    private static final String[] AUDIO_CHANNEL_VALUES = {"2", "51", "71"};
    private static final String[] AUDIO_CHANNEL_LABELS = {"2.0", "5.1", "7.1"};

    private static final class SwitchRowBinding {
        final View row;
        final CheckBox toggle;
        final int titleRes;
        final String prefKey;
        final boolean defaultVal;

        SwitchRowBinding(View row, CheckBox toggle, int titleRes, String prefKey, boolean defaultVal) {
            this.row = row;
            this.toggle = toggle;
            this.titleRes = titleRes;
            this.prefKey = prefKey;
            this.defaultVal = defaultVal;
        }
    }

    private final java.util.List<SwitchRowBinding> switchBindings = new java.util.ArrayList<>();

    private static FilterTab pendingRestoredFilter;

    private final Activity activity;
    private final LinearLayout filterBarWrap;
    private final Button[] filterButtons = new Button[FilterTab.values().length];
    private final TextView scopeHintText;
    private FilterTab activeFilter = FilterTab.DISPLAY;
    private boolean advancedDisplayExpanded = false;

    private final LinearLayout columnsContainer;
    private final LinearLayout leftColumn, rightColumn;

    // Section wrappers for clean one-page filtering
    private final LinearLayout displayGroup, inputGroup, appearanceGroup, audioGroup, toolsGroup;

    // Display & Bitrate inline controls
    private final QualityModeBar modes;
    private final View quality, presetRow;
    private final CheckBox defaultVirtualScreenSwitch;
    private final View defaultVirtualScreenRow;
    private final CheckBox smartDisplaySwitch;
    private final View smartDisplayRow;
    private final CheckBox portraitSuperScreenSwitch;
    private final View portraitSuperScreenRow;
    private final CheckBox autoBitrateSwitch;
    private final View autoBitrateRow;
    private final SeekBar bitrateSlider;
    private final TextView bitrateSliderValue;
    private final Button[] quickResChips = new Button[QUICK_RES_VALUES.length];
    private final List<Button> quickFpsChips = new ArrayList<>();
    private final List<Integer> shownFpsOptions = new ArrayList<>();
    private Button customFpsChip;
    private final LinearLayout resWrap;
    private final TextView resLabel;
    private final HorizontalScrollView resScroll;
    private final LinearLayout fpsWrap;
    private final TextView fpsLabel;
    private final LinearLayout fpsTrackRow;
    private final HorizontalScrollView fpsScroll;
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
    private final CheckBox gyroMouseSwitch;
    private final View gyroMouseRow;
    private final CheckBox shortcutsBarSwitch;
    private final View shortcutsBarRow;
    private final CheckBox pcKeyboardSwitch;
    private final View pcKeyboardRow;
    private final CheckBox handleAutoDimSwitch;
    private final View handleAutoDimRow;

    // Appearance inline theme controls
    private final Button themeLightBtn, themeDarkBtn, themeAutoBtn;

    // Audio inline controls
    private final Button[] audioChannelBtns = new Button[AUDIO_CHANNEL_VALUES.length];
    private final CheckBox hostAudioSwitch;
    private final View hostAudioRow;

    // Detail values & switches
    private final TextView codecValue, systemShortcutsValue, hwPadValue,
            gamepadValue, hostValue, autoUnlockValue, rendezvousValue, versionValue;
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

        // Top V6.6 4-tab bar (画面 | 操控 | 音频 | 连接)
        android.util.DisplayMetrics dm = getResources().getDisplayMetrics();
        float density = dm.density > 0f ? dm.density : 1f;
        boolean shortLandscape = (dm.heightPixels / density) < 500f && dm.widthPixels > dm.heightPixels;
        filterBarWrap = new LinearLayout(activity);
        filterBarWrap.setOrientation(HORIZONTAL);
        filterBarWrap.setGravity(Gravity.CENTER_VERTICAL);
        filterBarWrap.setPadding(dp(3), dp(3), dp(3), dp(3));
        GradientDrawable tabTrackBg = new GradientDrawable();
        tabTrackBg.setCornerRadius(12 * density);
        tabTrackBg.setColor(ContextCompat.getColor(activity, R.color.airbuddy_mode_track));
        tabTrackBg.setStroke(Math.max(1, Math.round(density)), ContextCompat.getColor(activity, R.color.piulink_divider));
        filterBarWrap.setBackground(tabTrackBg);
        FilterTab[] tabs = FilterTab.values();
        int pillHeightDp = shortLandscape ? 32 : 36;
        for (int i = 0; i < tabs.length; i++) {
            final FilterTab tab = tabs[i];
            String tabLabel = activity.getString(tab.labelRes);
            Button pill = createPillButton(tabLabel, 12.5f, pillHeightDp, 4);
            pill.setSingleLine(true);
            pill.setMaxLines(1);
            pill.setEllipsize(TextUtils.TruncateAt.END);
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                pill.setAutoSizeTextTypeUniformWithConfiguration(
                        10, 13, 1, TypedValue.COMPLEX_UNIT_SP);
            }
            pill.setOnClickListener(v -> {
                if (activeFilter != tab) {
                    activeFilter = tab;
                    applyFilterVisibility();
                    updateFilterPills();
                }
            });
            float weight = Math.max(1.0f, Math.min(1.45f, tabLabel.length() / 6.8f));
            LayoutParams lp = new LayoutParams(0, -2, weight);
            if (i > 0) lp.setMarginStart(dp(2));
            filterBarWrap.addView(pill, lp);
            filterButtons[i] = pill;
        }
        LayoutParams filterLp = new LayoutParams(-1, -2);
        filterLp.topMargin = dp(2);
        filterLp.bottomMargin = dp(shortLandscape ? 8 : 10);
        addView(filterBarWrap, filterLp);

        // V6.7 Scope Hint Bar directly under top category tabs
        LinearLayout scopeHintBox = new LinearLayout(activity);
        scopeHintBox.setOrientation(HORIZONTAL);
        scopeHintBox.setGravity(Gravity.CENTER_VERTICAL);
        scopeHintBox.setPadding(dp(12), dp(9), dp(12), dp(9));
        int blueAccent = ContextCompat.getColor(activity, R.color.piulink_blue);
        GradientDrawable hintBg = new GradientDrawable(
                GradientDrawable.Orientation.LEFT_RIGHT,
                new int[]{
                        (blueAccent & 0x00FFFFFF) | 0x24000000,
                        (blueAccent & 0x00FFFFFF) | 0x0A000000
                });
        hintBg.setCornerRadius(12 * density);
        hintBg.setStroke(Math.max(1, Math.round(density)), (blueAccent & 0x00FFFFFF) | 0x38000000);
        scopeHintBox.setBackground(hintBg);

        TextView hintDot = new TextView(activity);
        hintDot.setText("i");
        hintDot.setGravity(Gravity.CENTER);
        hintDot.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f);
        hintDot.setTypeface(Typeface.create("sans-serif-medium", Typeface.BOLD));
        hintDot.setTextColor(blueAccent);
        GradientDrawable dotBg = new GradientDrawable();
        dotBg.setShape(GradientDrawable.OVAL);
        dotBg.setColor((blueAccent & 0x00FFFFFF) | 0x22000000);
        hintDot.setBackground(dotBg);
        LayoutParams dotLp = new LayoutParams(dp(18), dp(18));
        dotLp.setMarginEnd(dp(8));
        scopeHintBox.addView(hintDot, dotLp);

        scopeHintText = label(12.5f, R.color.piulink_text_primary);
        scopeHintText.setLineSpacing(dp(2), 1f);
        scopeHintBox.addView(scopeHintText, new LayoutParams(0, -2, 1f));
        LayoutParams hintLp = new LayoutParams(-1, -2);
        hintLp.bottomMargin = dp(shortLandscape ? 10 : 14);
        addView(scopeHintBox, hintLp);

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

        // Inline global virtual-screen default switch
        View[] defaultVirtualRowOut = new View[1];
        defaultVirtualScreenSwitch = addSwitchRow(studioCard, R.string.settings_default_virtual_screen,
                activity.getString(R.string.settings_default_virtual_screen_sub),
                MonitorSelection.PREF_GLOBAL_DEFAULT_VIRTUAL_SCREEN, false, true, defaultVirtualRowOut);
        defaultVirtualScreenRow = defaultVirtualRowOut[0];

        // Inline Smart Super Display switch (matches master_4 & master_5)
        View[] smartRowOut = new View[1];
        smartDisplaySwitch = addSwitchRow(studioCard, R.string.settings_quick_smart_display,
                activity.getString(R.string.settings_smart_display_sub),
                "checkbox_smart_display", true, true, smartRowOut);
        smartDisplayRow = smartRowOut[0];
        View[] portraitRow = new View[1];
        portraitSuperScreenSwitch = addSwitchRow(studioCard, R.string.settings_portrait_super_screen,
                activity.getString(R.string.settings_portrait_super_screen_sub),
                MonitorSelection.PORTRAIT_SUPER_SCREEN, false, true, portraitRow);
        portraitSuperScreenRow = portraitRow[0];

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
                PreferenceConfiguration.noteDisplaySettingsChanged(activity);
                refresh(true);
            });
            resTrack.addView(chip, new LayoutParams(-2, -2));
            quickResChips[i] = chip;
        }
        Button resMore = createSegmentButton(activity.getString(R.string.settings_quick_more));
        resMore.setTextColor(ContextCompat.getColor(activity, R.color.piulink_blue));
        resMore.setOnClickListener(v -> showCustomResolutionDialog());
        resTrack.addView(resMore, new LayoutParams(-2, -2));
        resScroll.addView(resTrack);
        resWrap.addView(resScroll, new LayoutParams(-2, -2));
        studioCard.addView(resWrap, new LayoutParams(-1, -2));
        addDivider(studioCard);

        // Inline Frame Rate row (same supported rates as the in-stream frame-rate picker)
        fpsWrap = new LinearLayout(activity);
        fpsWrap.setOrientation(HORIZONTAL);
        fpsWrap.setGravity(Gravity.CENTER_VERTICAL);
        fpsWrap.setPaddingRelative(dp(16), dp(10), dp(16), dp(10));
        fpsLabel = label(14.5f, R.color.piulink_text_primary);
        fpsLabel.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        fpsLabel.setText(R.string.settings_quick_fps);
        fpsWrap.addView(fpsLabel, new LayoutParams(0, -2, 1));
        fpsTrackRow = createSegmentTrack();
        fpsScroll = new HorizontalScrollView(activity);
        fpsScroll.setHorizontalScrollBarEnabled(false);
        fpsTrack = new LinearLayout(activity);
        fpsTrack.setOrientation(HORIZONTAL);
        fpsTrack.setGravity(Gravity.CENTER_VERTICAL);
        fpsScroll.addView(fpsTrack);
        fpsTrackRow.addView(fpsScroll, new LayoutParams(0, -2, 1f));
        customFpsChip = createSegmentButton(activity.getString(R.string.settings_custom_fps));
        customFpsChip.setOnClickListener(v -> showCustomFpsDialog());
        fpsTrackRow.addView(customFpsChip, new LayoutParams(-2, -2));
        Button fpsMore = createSegmentButton(activity.getString(R.string.settings_quick_more));
        fpsMore.setTextColor(ContextCompat.getColor(activity, R.color.piulink_blue));
        fpsMore.setOnClickListener(v -> showFrameRateDialog());
        fpsTrackRow.addView(fpsMore, new LayoutParams(-2, -2));
        fpsWrap.addView(fpsTrackRow, new LayoutParams(-2, -2));
        studioCard.addView(fpsWrap, new LayoutParams(-1, -2));
        TextView displayScopeHint = label(12f, R.color.piulink_text_secondary);
        displayScopeHint.setText(R.string.settings_quick_display_scope_hint);
        displayScopeHint.setPaddingRelative(dp(16), 0, dp(16), dp(10));
        studioCard.addView(displayScopeHint, new LayoutParams(-1, -2));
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

        // Glacier Bitrate Slider row (0.5..150 Mbps, 0.5 Mbps step matching detail page)
        LinearLayout sliderRow = new LinearLayout(activity);
        sliderRow.setOrientation(HORIZONTAL);
        sliderRow.setGravity(Gravity.CENTER_VERTICAL);
        sliderRow.setPaddingRelative(dp(16), dp(2), dp(16), dp(8));
        bitrateSlider = new SeekBar(activity);
        bitrateSlider.setMax((BITRATE_MAX_KBPS - BITRATE_MIN_KBPS) / BITRATE_STEP_KBPS);
        int accentTint = ContextCompat.getColor(activity, R.color.piulink_blue);
        int trackTint = ContextCompat.getColor(activity, R.color.airbuddy_mode_track);
        bitrateSlider.setProgressTintList(ColorStateList.valueOf(accentTint));
        bitrateSlider.setProgressBackgroundTintList(ColorStateList.valueOf(trackTint));
        GradientDrawable thumbDrawable = new GradientDrawable();
        thumbDrawable.setShape(GradientDrawable.OVAL);
        thumbDrawable.setSize(dp(20), dp(20));
        thumbDrawable.setColor(accentTint);
        thumbDrawable.setStroke(dp(2), ContextCompat.getColor(activity, R.color.piulink_surface));
        bitrateSlider.setThumb(thumbDrawable);
        bitrateSlider.setThumbTintList(null);
        bitrateSlider.setSplitTrack(false);
        bitrateSliderValue = label(13f, R.color.piulink_text_secondary);
        bitrateSliderValue.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        bitrateSliderValue.setMinWidth(dp(64));
        bitrateSliderValue.setGravity(Gravity.END);
        bitrateSlider.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override
            public void onProgressChanged(SeekBar seekBar, int progress, boolean fromUser) {
                int kbps = BITRATE_MIN_KBPS + progress * BITRATE_STEP_KBPS;
                bitrateSliderValue.setText(formatBitrateMbps(kbps));
                if (fromUser && !updatingSlider) {
                    PreferenceManager.getDefaultSharedPreferences(activity).edit()
                            .putBoolean("checkbox_auto_bitrate", false)
                            .putInt("seekbar_bitrate_kbps", kbps)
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

        // Video codec & advanced picture + performance monitor card (collapsed by default per V6.7)
        LinearLayout displayCard = createGroupCard(displayGroup);
        ((LayoutParams) displayCard.getLayoutParams()).topMargin = dp(12);
        LinearLayout advToggleRow = new LinearLayout(activity);
        advToggleRow.setOrientation(HORIZONTAL);
        advToggleRow.setGravity(Gravity.CENTER_VERTICAL);
        advToggleRow.setMinimumHeight(dp(54));
        advToggleRow.setPaddingRelative(dp(16), dp(11), dp(16), dp(11));
        applyRippleForeground(advToggleRow);
        advToggleRow.setFocusable(true);
        advToggleRow.setClickable(true);
        FluidMotion.installPressSpring(advToggleRow, 0.985f);

        LinearLayout advToggleCopy = new LinearLayout(activity);
        advToggleCopy.setOrientation(VERTICAL);
        TextView advToggleTitle = label(14.5f, R.color.piulink_text_primary);
        advToggleTitle.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        advToggleTitle.setText(R.string.settings_advanced_picture_toggle_title);
        advToggleCopy.addView(advToggleTitle, new LayoutParams(-1, -2));
        TextView advToggleSub = label(12f, R.color.piulink_text_secondary);
        advToggleSub.setText(R.string.settings_advanced_picture_toggle_sub);
        advToggleSub.setPadding(0, dp(2), dp(8), 0);
        advToggleCopy.addView(advToggleSub, new LayoutParams(-1, -2));
        advToggleRow.addView(advToggleCopy, new LayoutParams(0, -2, 1f));

        TextView advChevron = label(14f, R.color.piulink_blue);
        advChevron.setText("▾");
        advChevron.setTypeface(Typeface.create("sans-serif-medium", Typeface.BOLD));
        advToggleRow.addView(advChevron, new LayoutParams(-2, -2));
        displayCard.addView(advToggleRow, new LayoutParams(-1, -2));

        LinearLayout advBody = column();
        advBody.setVisibility(GONE);
        addDivider(advBody);
        codecValue = addSectionRow(advBody, R.string.settings_row_codec_advanced, 7, true, open, sections);
        View[] perfRowOut = new View[1];
        perfSwitch = addSwitchRow(advBody, R.string.settings_row_perf_overlay,
                HudPreferences.KEY_ENABLE_PERF_OVERLAY, false, false, perfRowOut);
        perfRow = perfRowOut[0];
        displayCard.addView(advBody, new LayoutParams(-1, -2));

        advToggleRow.setOnClickListener(v -> {
            advancedDisplayExpanded = !advancedDisplayExpanded;
            advBody.setVisibility(advancedDisplayExpanded ? VISIBLE : GONE);
            advChevron.setText(advancedDisplayExpanded ? "▴" : "▾");
        });

        // 2. 操控与手柄 (Controls & Gamepad)
        inputGroup = column();
        leftColumn.addView(inputGroup, new LayoutParams(-1, -2));
        addSectionHeading(inputGroup, R.string.settings_group_input, true);
        LinearLayout inputCard = createGroupCard(inputGroup);

        // Inline Touch Mode segmented control (触控板 / 直触)
        LinearLayout touchSegWrap = new LinearLayout(activity);
        touchSegWrap.setOrientation(HORIZONTAL);
        touchSegWrap.setGravity(Gravity.CENTER_VERTICAL);
        touchSegWrap.setPaddingRelative(dp(16), dp(12), dp(16), dp(12));
        LinearLayout touchTitleCol = new LinearLayout(activity);
        touchTitleCol.setOrientation(VERTICAL);
        TextView touchSegLabel = label(14.5f, R.color.piulink_text_primary);
        touchSegLabel.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        touchSegLabel.setText(R.string.stream_touch_mode);
        touchTitleCol.addView(touchSegLabel, new LayoutParams(-1, -2));
        TextView touchSegSub = label(12f, R.color.piulink_text_secondary);
        touchSegSub.setText(R.string.settings_touch_mode_sub);
        touchSegSub.setPadding(0, dp(2), dp(8), 0);
        touchTitleCol.addView(touchSegSub, new LayoutParams(-1, -2));
        touchSegWrap.addView(touchTitleCol, new LayoutParams(0, -2, 1));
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
        sections[3] = touchSegWrap;
        addDivider(inputCard);

        View[] cursorRowOut = new View[1];
        localCursorSwitch = addSwitchRow(inputCard, R.string.title_checkbox_local_cursor,
                activity.getString(R.string.settings_local_cursor_sub),
                "checkbox_local_cursor", true, true, cursorRowOut);
        localCursorRow = cursorRowOut[0];
        if (activity.getPackageManager().hasSystemFeature(PackageManager.FEATURE_SENSOR_GYROSCOPE)) {
            View[] gyroRowOut = new View[1];
            gyroMouseSwitch = addSwitchRow(inputCard, R.string.title_checkbox_gyro_mouse,
                    activity.getString(R.string.summary_checkbox_gyro_mouse),
                    PreferenceConfiguration.GYRO_MOUSE_PREF_STRING, false, true, gyroRowOut);
            gyroMouseRow = gyroRowOut[0];
        } else {
            gyroMouseSwitch = null;
            gyroMouseRow = null;
        }
        addActionRow(inputCard, R.string.stream_gesture_guide_title, false, true, () -> {
            boolean trackpad = PreferenceManager.getDefaultSharedPreferences(activity)
                    .getBoolean("checkbox_touchscreen_trackpad", true);
            StreamGesturesGuideDialog.show(activity, trackpad);
        });
        View[] shortcutsBarRowOut = new View[1];
        shortcutsBarSwitch = addSwitchRow(inputCard, R.string.drawer_shortcuts, StreamLayout.BAR,
                true, true, shortcutsBarRowOut);
        shortcutsBarRow = shortcutsBarRowOut[0];
        View[] pcKeyboardRowOut = new View[1];
        pcKeyboardSwitch = addSwitchRow(inputCard, R.string.use_pc_keyboard, StreamLayout.PC,
                false, true, pcKeyboardRowOut);
        pcKeyboardRow = pcKeyboardRowOut[0];
        View[] handleAutoDimRowOut = new View[1];
        handleAutoDimSwitch = addSwitchRow(inputCard, R.string.stream_handle_auto_dim,
                StreamLayout.HANDLE_AUTO_DIM, true, true, handleAutoDimRowOut);
        handleAutoDimRow = handleAutoDimRowOut[0];
        addActionRow(inputCard, R.string.settings_row_shortcuts_mapping, false, true,
                () -> new KeyMappingEditor(activity).show());
        systemShortcutsValue = addActionRow(inputCard,
                R.string.settings_row_system_shortcuts_accessibility,
                activity.getString(R.string.settings_row_system_shortcuts_subtitle),
                true, true, this::showAccessibilityGuideDialog);
        hwPadValue = addSectionRow(inputCard, R.string.settings_row_external_gamepad, 2, true, open, sections);
        gamepadValue = addSectionRow(inputCard, R.string.settings_row_virtual_gamepad, 4, true, open, sections);
        addActionRow(inputCard, R.string.settings_more_input, false, false, () -> open.accept(3));

        // 3. 外观与体验 (Appearance & Experience)
        appearanceGroup = column();
        leftColumn.addView(appearanceGroup, new LayoutParams(-1, -2));
        addSectionHeading(appearanceGroup, R.string.settings_group_appearance, true);
        LinearLayout appearanceCard = createGroupCard(appearanceGroup);

        // Inline Light / Dark / Auto theme segmented toggle (V6.6 3-way)
        LinearLayout themeSegWrap = new LinearLayout(activity);
        themeSegWrap.setOrientation(HORIZONTAL);
        themeSegWrap.setGravity(Gravity.CENTER_VERTICAL);
        themeSegWrap.setPaddingRelative(dp(16), dp(12), dp(16), dp(12));
        TextView themeSegLabel = label(14.5f, R.color.piulink_text_primary);
        themeSegLabel.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        themeSegLabel.setText(R.string.display_theme);
        themeSegWrap.addView(themeSegLabel, new LayoutParams(0, -2, 1));
        LinearLayout themeTrack = createSegmentTrack();
        themeLightBtn = createSegmentButton(activity.getString(R.string.settings_quick_theme_light));
        themeDarkBtn = createSegmentButton(activity.getString(R.string.settings_quick_theme_dark));
        themeAutoBtn = createSegmentButton(activity.getString(R.string.settings_quick_theme_auto));
        themeLightBtn.setOnClickListener(v -> applyThemeChoice("light"));
        themeDarkBtn.setOnClickListener(v -> applyThemeChoice("dark"));
        themeAutoBtn.setOnClickListener(v -> applyThemeChoice("system"));
        themeTrack.addView(themeLightBtn, new LayoutParams(-2, -2));
        themeTrack.addView(themeDarkBtn, new LayoutParams(-2, -2));
        themeTrack.addView(themeAutoBtn, new LayoutParams(-2, -2));
        themeSegWrap.addView(themeTrack, new LayoutParams(-2, -2));
        appearanceCard.addView(themeSegWrap, new LayoutParams(-1, -2));
        sections[6] = themeSegWrap;
        addDivider(appearanceCard);

        View[] pipRowOut = new View[1];
        pipSwitch = addSwitchRow(appearanceCard, R.string.settings_row_pip,
                activity.getString(R.string.settings_pip_sub),
                "checkbox_enable_pip", true, true, pipRowOut);
        pipRow = pipRowOut[0];
        addActionRow(appearanceCard, R.string.settings_more_appearance, false, false, () -> open.accept(6));

        // 4. 音频 (Audio)
        audioGroup = column();
        rightColumn.addView(audioGroup, new LayoutParams(-1, -2));
        addSectionHeading(audioGroup, R.string.settings_sound, true);
        LinearLayout audioGamepadCard = createGroupCard(audioGroup);

        // Inline Audio Channels segmented selector (2.0 / 5.1 / 7.1)
        LinearLayout audioSegWrap = new LinearLayout(activity);
        audioSegWrap.setOrientation(HORIZONTAL);
        audioSegWrap.setGravity(Gravity.CENTER_VERTICAL);
        audioSegWrap.setPaddingRelative(dp(16), dp(12), dp(16), dp(12));
        TextView audioSegLabel = label(14.5f, R.color.piulink_text_primary);
        audioSegLabel.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        audioSegLabel.setText(R.string.settings_audio_channels);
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
        sections[1] = audioSegWrap;
        addDivider(audioGamepadCard);

        View[] hostAudioRowOut = new View[1];
        hostAudioSwitch = addSwitchRow(audioGamepadCard, R.string.settings_quick_host_audio,
                activity.getString(R.string.settings_host_audio_sub),
                "checkbox_host_audio", false, true, hostAudioRowOut);
        hostAudioRow = hostAudioRowOut[0];
        addActionRow(audioGamepadCard, R.string.settings_more_audio, false, false, () -> open.accept(1));

        // 5. 工具与帮助 (Tools & Help)
        toolsGroup = column();
        rightColumn.addView(toolsGroup, new LayoutParams(-1, -2));
        addSectionHeading(toolsGroup, R.string.settings_group_tools, true);
        LinearLayout toolsCard = createGroupCard(toolsGroup);
        hostValue = addSectionRow(toolsCard, R.string.settings_row_host_options, 5, true, open, sections);
        autoUnlockValue = addActionRow(toolsCard, R.string.settings_auto_unlock_title, true, true,
                () -> AutoUnlockDialog.showForSavedHosts(activity, () -> refresh(false)));
        rendezvousValue = addActionRow(toolsCard, R.string.title_rendezvous_servers,
                activity.getString(R.string.settings_rendezvous_sub), true, true,
                () -> RendezvousServersDialog.show(activity, () -> refresh(false)));
        addActionRow(toolsCard, R.string.settings_row_view_logs, false, true,
                () -> activity.startActivity(new Intent(activity, LogActivity.class)));
        versionValue = addActionRow(toolsCard, R.string.check_for_update, true, true,
                () -> {
                    activity.startActivity(new Intent(activity, UpdateActivity.class));
                    PiuLinkTransitions.applyModalEnter(activity);
                });
        addActionRow(toolsCard, R.string.settings_row_tailscale,
                activity.getString(R.string.settings_tailscale_sub), false, true,
                () -> TailscaleLauncher.openAppOrPlayStore(activity));
        addActionRow(toolsCard, R.string.settings_connection_guide, false, true,
                () -> activity.startActivity(new Intent(activity, SetupActivity.class)));
        addActionRow(toolsCard, R.string.beginner_guide, false, false,
                () -> activity.startActivity(new Intent(activity, BeginnerGuideActivity.class)));

        // V6.7 Auto-save footer note
        LinearLayout autoSaveFooter = new LinearLayout(activity);
        autoSaveFooter.setOrientation(HORIZONTAL);
        autoSaveFooter.setGravity(Gravity.CENTER_VERTICAL);
        autoSaveFooter.setPadding(dp(14), dp(10), dp(14), dp(10));
        GradientDrawable footerBg = new GradientDrawable();
        footerBg.setCornerRadius(12 * density);
        footerBg.setColor(ContextCompat.getColor(activity, R.color.piulink_surface));
        footerBg.setStroke(Math.max(1, Math.round(density)), ContextCompat.getColor(activity, R.color.piulink_divider));
        autoSaveFooter.setBackground(footerBg);
        View okDot = new View(activity);
        GradientDrawable okDotBg = new GradientDrawable();
        okDotBg.setShape(GradientDrawable.OVAL);
        okDotBg.setColor(ContextCompat.getColor(activity, R.color.piulink_success));
        okDot.setBackground(okDotBg);
        LayoutParams okDotLp = new LayoutParams(dp(7), dp(7));
        okDotLp.setMarginEnd(dp(8));
        autoSaveFooter.addView(okDot, okDotLp);
        TextView autoSaveText = label(12f, R.color.piulink_text_secondary);
        autoSaveText.setText(R.string.settings_autosave_footer_note);
        autoSaveFooter.addView(autoSaveText, new LayoutParams(0, -2, 1f));
        LayoutParams autoSaveLp = new LayoutParams(-1, -2);
        autoSaveLp.topMargin = dp(14);
        addView(autoSaveFooter, autoSaveLp);

        if (pendingRestoredFilter != null) {
            activeFilter = pendingRestoredFilter;
            pendingRestoredFilter = null;
        }
        updateFilterPills();
        applyFilterVisibility();
    }

    public String getActiveFilterName() {
        return activeFilter != null ? activeFilter.name() : FilterTab.DISPLAY.name();
    }

    public void setActiveFilterByName(String name) {
        if (TextUtils.isEmpty(name)) return;
        try {
            FilterTab target = FilterTab.valueOf(name);
            if (activeFilter != target) {
                activeFilter = target;
                applyFilterVisibility();
                updateFilterPills();
            }
        } catch (IllegalArgumentException ignored) {
        }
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
        boolean defaultVirtualScreen = store.getBoolean(
                MonitorSelection.PREF_GLOBAL_DEFAULT_VIRTUAL_SCREEN, false);
        defaultVirtualScreenSwitch.setChecked(defaultVirtualScreen);
        defaultVirtualScreenRow.setContentDescription(activity.getString(R.string.settings_default_virtual_screen) + " · "
                + activity.getString(defaultVirtualScreen ? R.string.settings_on_state : R.string.settings_off_state));
        boolean portrait = store.getBoolean(MonitorSelection.PORTRAIT_SUPER_SCREEN, false);
        portraitSuperScreenSwitch.setChecked(portrait);
        portraitSuperScreenSwitch.setEnabled(smart);
        portraitSuperScreenRow.setEnabled(smart);
        portraitSuperScreenRow.setClickable(smart);
        portraitSuperScreenRow.setAlpha(smart ? 1f : 0.42f);
        portraitSuperScreenRow.setContentDescription(activity.getString(R.string.settings_portrait_super_screen) + " · "
                + activity.getString(portrait ? R.string.settings_on_state : R.string.settings_off_state));

        autoBitrateSwitch.setChecked(prefs.autoBitrate);
        autoBitrateRow.setContentDescription(activity.getString(R.string.settings_quick_bitrate_auto) + " · "
                + activity.getString(prefs.autoBitrate ? R.string.settings_on_state : R.string.settings_off_state));

        presetRow.setVisibility(prefs.autoBitrate ? VISIBLE : GONE);
        modes.setVisibility(prefs.autoBitrate ? VISIBLE : GONE);

        int selectedMode = Arrays.asList(modeValues).indexOf(prefs.autoBitrateMode);
        modes.select(selectedMode >= 0 ? selectedMode : Arrays.asList(modeValues).indexOf("balanced"), animate);

        int clampedKbps = Math.max(BITRATE_MIN_KBPS, Math.min(BITRATE_MAX_KBPS, prefs.bitrate));
        int sliderProgress = Math.round((clampedKbps - BITRATE_MIN_KBPS) / (float) BITRATE_STEP_KBPS);
        updatingSlider = true;
        bitrateSlider.setProgress(sliderProgress);
        bitrateSliderValue.setText(formatBitrateMbps(clampedKbps));
        updatingSlider = false;

        String currentRes = prefs.width + "x" + prefs.height;
        for (int i = 0; i < QUICK_RES_VALUES.length; i++) {
            boolean active = "smart".equals(QUICK_RES_VALUES[i]) ? smart : (!smart && QUICK_RES_VALUES[i].equals(currentRes));
            styleSegmentState(quickResChips[i], active);
        }
        List<Integer> rawFpsOptions = StreamFrameRateChoices.forSettings(activity, prefs);
        List<Integer> fpsOptions = compactFpsPresets(rawFpsOptions);
        if (!fpsOptions.isEmpty()) {
            updateFpsOptions(fpsOptions);
        }
        int currentFps = prefs.fps;
        boolean presetFps = false;
        Button activeFpsChip = null;
        for (int i = 0; i < quickFpsChips.size() && i < shownFpsOptions.size(); i++) {
            boolean active = shownFpsOptions.get(i) == currentFps;
            styleSegmentState(quickFpsChips.get(i), active);
            if (active) {
                presetFps = true;
                activeFpsChip = quickFpsChips.get(i);
            }
        }
        if (customFpsChip != null) {
            styleSegmentState(customFpsChip, !presetFps);
            customFpsChip.setText(presetFps ? activity.getString(R.string.settings_custom_fps) : String.valueOf(currentFps));
        }
        if (activeFpsChip != null) {
            final Button selectedChip = activeFpsChip;
            fpsScroll.post(() -> {
                if (selectedChip.getWidth() <= 0 || fpsScroll.getWidth() <= 0) return;
                int target = Math.max(0, selectedChip.getRight() - fpsScroll.getWidth() + dp(10));
                fpsScroll.smoothScrollTo(target, 0);
            });
        }

        styleSegmentState(touchTrackpadBtn, prefs.touchscreenTrackpad);
        styleSegmentState(touchDirectBtn, !prefs.touchscreenTrackpad);

        boolean cursorOn = store.getBoolean("checkbox_local_cursor", true);
        localCursorSwitch.setChecked(cursorOn);
        localCursorRow.setContentDescription(activity.getString(R.string.title_checkbox_local_cursor) + " · "
                + activity.getString(cursorOn ? R.string.settings_on_state : R.string.settings_off_state));
        if (gyroMouseSwitch != null && gyroMouseRow != null) {
            boolean gyroOn = store.getBoolean(PreferenceConfiguration.GYRO_MOUSE_PREF_STRING, false);
            gyroMouseSwitch.setChecked(gyroOn);
            gyroMouseRow.setContentDescription(activity.getString(R.string.title_checkbox_gyro_mouse) + " · "
                    + activity.getString(gyroOn ? R.string.settings_on_state : R.string.settings_off_state));
        }

        boolean shortcutsBarOn = StreamLayout.barEnabled(store);
        shortcutsBarSwitch.setChecked(shortcutsBarOn);
        shortcutsBarRow.setContentDescription(activity.getString(R.string.drawer_shortcuts) + " · "
                + activity.getString(shortcutsBarOn ? R.string.settings_on_state : R.string.settings_off_state));
        boolean pcKeyboardOn = store.getBoolean(StreamLayout.PC, false);
        pcKeyboardSwitch.setChecked(pcKeyboardOn);
        pcKeyboardRow.setContentDescription(activity.getString(R.string.use_pc_keyboard) + " · "
                + activity.getString(pcKeyboardOn ? R.string.settings_on_state : R.string.settings_off_state));
        boolean handleAutoDimOn = StreamLayout.handleAutoDim(store);
        handleAutoDimSwitch.setChecked(handleAutoDimOn);
        handleAutoDimRow.setContentDescription(activity.getString(R.string.stream_handle_auto_dim) + " · "
                + activity.getString(handleAutoDimOn ? R.string.settings_on_state : R.string.settings_off_state));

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
        if (systemShortcutsValue != null) {
            boolean interceptorPrefOn = store.getBoolean("checkbox_keyboard_interceptor", false);
            boolean interceptorRunning = KeyInterceptorService.isServiceRunning;
            if (interceptorPrefOn && interceptorRunning) {
                systemShortcutsValue.setText(R.string.accessibility_status_enabled);
                systemShortcutsValue.setTextColor(ContextCompat.getColor(activity, R.color.piulink_blue));
            } else if (interceptorPrefOn) {
                systemShortcutsValue.setText(R.string.accessibility_status_need_system);
                systemShortcutsValue.setTextColor(ContextCompat.getColor(activity, R.color.piulink_text_secondary));
            } else {
                systemShortcutsValue.setText(R.string.accessibility_status_disabled);
                systemShortcutsValue.setTextColor(ContextCompat.getColor(activity, R.color.piulink_text_secondary));
            }
        }
        hwPadValue.setText(prefs.multiController ? R.string.detail_separate_pads : R.string.detail_one_pad);
        gamepadValue.setText(prefs.onscreenController ? R.string.settings_on_state : R.string.settings_off_state);
        hostValue.setText(prefs.playHostAudio ? R.string.detail_both_devices : R.string.detail_client_only);

        String rawTheme = store.getString("display_theme", "dark");
        styleSegmentState(themeLightBtn, "light".equals(rawTheme));
        styleSegmentState(themeDarkBtn, "dark".equals(rawTheme));
        styleSegmentState(themeAutoBtn, "system".equals(rawTheme));

        boolean perfOn = HudPreferences.isEnabled(store);
        perfSwitch.setChecked(perfOn);
        perfRow.setContentDescription(activity.getString(R.string.settings_row_perf_overlay) + " · "
                + activity.getString(perfOn ? R.string.settings_on_state : R.string.settings_off_state));

        boolean pipOn = store.getBoolean("checkbox_enable_pip", true);
        pipSwitch.setChecked(pipOn);
        pipRow.setContentDescription(activity.getString(R.string.settings_row_pip) + " · "
                + activity.getString(pipOn ? R.string.settings_on_state : R.string.settings_off_state));

        for (SwitchRowBinding binding : switchBindings) {
            boolean checked = readSwitchValue(store, binding.prefKey, binding.defaultVal);
            binding.toggle.setChecked(checked);
            binding.row.setContentDescription(activity.getString(binding.titleRes) + " · "
                    + activity.getString(checked ? R.string.settings_on_state : R.string.settings_off_state));
        }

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

    private void showAccessibilityGuideDialog() {
        new TouchDialog(activity)
                .setTitle(R.string.accessibility_guide_title)
                .setMessage(R.string.accessibility_guide_steps)
                .setPositiveButton(R.string.accessibility_btn_open_settings, (d, w) -> {
                    PreferenceManager.getDefaultSharedPreferences(activity).edit()
                            .putBoolean("checkbox_keyboard_interceptor", true)
                            .apply();
                    refresh(false);
                    try {
                        activity.startActivity(new Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS));
                    } catch (Exception e) {
                        Toast.makeText(activity, R.string.accessibility_settings_unavailable,
                                Toast.LENGTH_SHORT).show();
                    }
                })
                .setNeutralButton(R.string.accessibility_btn_open_app_info, (d, w) -> openAppDetailsSettings())
                .setNegativeButton(R.string.accessibility_btn_close, null)
                .show();
    }

    private void openAppDetailsSettings() {
        try {
            Intent intent = new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                    Uri.fromParts("package", activity.getPackageName(), null));
            activity.startActivity(intent);
        } catch (Exception e) {
            Toast.makeText(activity, R.string.accessibility_settings_unavailable,
                    Toast.LENGTH_SHORT).show();
        }
    }

    private void applyThemeChoice(String target) {
        SharedPreferences store = PreferenceManager.getDefaultSharedPreferences(activity);
        if (target.equals(store.getString("display_theme", "dark"))) {
            return;
        }
        pendingRestoredFilter = activeFilter;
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
        if (scopeHintText != null && activeFilter != null) {
            scopeHintText.setText(activeFilter.hintRes);
        }
        displayGroup.setVisibility(activeFilter == FilterTab.DISPLAY ? VISIBLE : GONE);
        inputGroup.setVisibility(activeFilter == FilterTab.INPUT ? VISIBLE : GONE);
        audioGroup.setVisibility(activeFilter == FilterTab.AUDIO ? VISIBLE : GONE);
        appearanceGroup.setVisibility(activeFilter == FilterTab.APPEARANCE ? VISIBLE : GONE);
        toolsGroup.setVisibility(activeFilter == FilterTab.CONNECT ? VISIBLE : GONE);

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
        if (active) {
            int blue = ContextCompat.getColor(activity, R.color.piulink_blue);
            GradientDrawable bg = new GradientDrawable();
            bg.setCornerRadius(9 * density);
            bg.setColor(ContextCompat.getColor(activity, R.color.piulink_blue_soft));
            bg.setStroke(Math.max(1, Math.round(density)), (blue & 0x00FFFFFF) | 0x55000000);
            chip.setBackground(bg);
            chip.setTextColor(blue);
            chip.setTypeface(Typeface.create("sans-serif-medium", Typeface.BOLD));
        } else {
            chip.setBackgroundColor(Color.TRANSPARENT);
            chip.setTextColor(ContextCompat.getColor(activity, R.color.piulink_text_secondary));
            chip.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        }
    }

    private LinearLayout createSegmentTrack() {
        float density = getResources().getDisplayMetrics().density;
        LinearLayout track = new LinearLayout(activity);
        track.setOrientation(HORIZONTAL);
        track.setPadding(dp(3), dp(3), dp(3), dp(3));
        GradientDrawable bg = new GradientDrawable();
        bg.setCornerRadius(10 * density);
        bg.setColor(ContextCompat.getColor(activity, R.color.airbuddy_mode_track));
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
        btn.setMinHeight(dp(32));
        btn.setMinimumHeight(dp(32));
        btn.setPadding(dp(11), 0, dp(11), 0);
        btn.setStateListAnimator(null);
        FluidMotion.installPressSpring(btn, 0.96f);
        return btn;
    }

    private void styleSegmentState(Button btn, boolean selected) {
        float density = getResources().getDisplayMetrics().density;
        if (selected) {
            int blue = ContextCompat.getColor(activity, R.color.piulink_blue);
            GradientDrawable bg = new GradientDrawable();
            bg.setCornerRadius(7.5f * density);
            bg.setColor(ContextCompat.getColor(activity, R.color.piulink_blue_soft));
            bg.setStroke(Math.max(1, Math.round(density)), (blue & 0x00FFFFFF) | 0x4D000000);
            btn.setBackground(bg);
            btn.setTextColor(blue);
            btn.setTypeface(Typeface.create("sans-serif-medium", Typeface.BOLD));
        } else {
            btn.setBackgroundColor(android.graphics.Color.TRANSPARENT);
            btn.setTextColor(ContextCompat.getColor(activity, R.color.piulink_text_secondary));
            btn.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        }
    }

    private void addSectionHeading(LinearLayout parent, int titleRes, boolean first) {
        float density = getResources().getDisplayMetrics().density;
        LinearLayout row = new LinearLayout(activity);
        row.setOrientation(HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setPaddingRelative(dp(6), dp(2), dp(8), dp(8));

        View accentBar = new View(activity);
        GradientDrawable barBg = new GradientDrawable(
                GradientDrawable.Orientation.TOP_BOTTOM,
                new int[]{0xFF6B96FF, 0xFF3261E7});
        barBg.setCornerRadius(3 * density);
        accentBar.setBackground(barBg);
        LayoutParams barLp = new LayoutParams(dp(4), dp(14));
        barLp.setMarginEnd(dp(8));
        row.addView(accentBar, barLp);

        TextView heading = label(13f, R.color.piulink_text_primary);
        heading.setText(titleRes);
        heading.setTypeface(Typeface.create("sans-serif-medium", Typeface.BOLD));
        if (Build.VERSION.SDK_INT >= 28) heading.setAccessibilityHeading(true);
        row.addView(heading, new LayoutParams(0, -2, 1f));

        LayoutParams lp = new LayoutParams(-1, -2);
        lp.topMargin = first ? dp(2) : dp(16);
        parent.addView(row, lp);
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
        return addNavigationRow(card, titleRes, null, showValue, showBottomDivider, action, null);
    }

    private TextView addActionRow(LinearLayout card, int titleRes, String subtitle, boolean showValue,
                                  boolean showBottomDivider, Runnable action) {
        return addNavigationRow(card, titleRes, subtitle, showValue, showBottomDivider, action, null);
    }

    private TextView addActionRow(LinearLayout card, CharSequence title, boolean showValue,
                                  boolean showBottomDivider, Runnable action) {
        return addNavigationRow(card, 0, title, null, showValue, showBottomDivider, action, null);
    }

    private TextView addNavigationRow(LinearLayout card, int titleRes, boolean showValue,
                                      boolean showBottomDivider, Runnable action, View[] rowOut) {
        return addNavigationRow(card, titleRes, null, null, showValue, showBottomDivider, action, rowOut);
    }

    private TextView addNavigationRow(LinearLayout card, int titleRes, String subtitle, boolean showValue,
                                      boolean showBottomDivider, Runnable action, View[] rowOut) {
        return addNavigationRow(card, titleRes, null, subtitle, showValue, showBottomDivider, action, rowOut);
    }

    private TextView addNavigationRow(LinearLayout card, int titleRes, CharSequence titleText, String subtitle,
                                      boolean showValue, boolean showBottomDivider, Runnable action, View[] rowOut) {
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

        LinearLayout titleCol = new LinearLayout(activity);
        titleCol.setOrientation(VERTICAL);
        TextView name = label(15f, R.color.piulink_text_primary);
        name.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        if (titleRes != 0) {
            name.setText(titleRes);
        } else if (titleText != null) {
            name.setText(titleText);
        }
        name.setMaxLines(1);
        name.setEllipsize(TextUtils.TruncateAt.END);
        titleCol.addView(name, new LayoutParams(-1, -2));
        if (!TextUtils.isEmpty(subtitle)) {
            TextView sub = label(12f, R.color.piulink_text_secondary);
            sub.setText(subtitle);
            sub.setMaxLines(2);
            sub.setEllipsize(TextUtils.TruncateAt.END);
            sub.setPadding(0, dp(2), 0, 0);
            titleCol.addView(sub, new LayoutParams(-1, -2));
        }
        line.addView(titleCol, new LayoutParams(0, -2, 1));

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

    private static String formatBitrateMbps(int kbps) {
        if (kbps % 1000 == 0) {
            return (kbps / 1000) + " Mbps";
        }
        return String.format(java.util.Locale.US, "%.1f Mbps", kbps / 1000.0);
    }

    private static boolean streamLayoutSwitchState(SharedPreferences store, String prefKey, boolean defaultVal) {
        if (StreamLayout.BAR.equals(prefKey)) {
            return StreamLayout.barEnabled(store);
        }
        if (StreamLayout.HANDLE_AUTO_DIM.equals(prefKey)) {
            return StreamLayout.handleAutoDim(store);
        }
        if (HudPreferences.KEY_ENABLE_PERF_OVERLAY.equals(prefKey)) {
            return HudPreferences.isEnabled(store);
        }
        return store.getBoolean(prefKey, defaultVal);
    }

    private CheckBox addSwitchRow(LinearLayout card, int titleRes, String prefKey,
                                  boolean defaultVal, boolean showBottomDivider, View[] rowOut) {
        return addSwitchRow(card, titleRes, null, prefKey, defaultVal, showBottomDivider, rowOut);
    }

    private CheckBox addSwitchRow(LinearLayout card, int titleRes, String subtitle, String prefKey,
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

        LinearLayout titleCol = new LinearLayout(activity);
        titleCol.setOrientation(VERTICAL);
        TextView name = label(15f, R.color.piulink_text_primary);
        name.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        name.setText(titleRes);
        name.setMaxLines(1);
        name.setEllipsize(TextUtils.TruncateAt.END);
        titleCol.addView(name, new LayoutParams(-1, -2));
        if (!TextUtils.isEmpty(subtitle)) {
            TextView sub = label(12f, R.color.piulink_text_secondary);
            sub.setText(subtitle);
            sub.setMaxLines(2);
            sub.setEllipsize(TextUtils.TruncateAt.END);
            sub.setPadding(0, dp(2), 0, 0);
            titleCol.addView(sub, new LayoutParams(-1, -2));
        }
        line.addView(titleCol, new LayoutParams(0, -2, 1));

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
            boolean current = streamLayoutSwitchState(store, prefKey, defaultVal);
            boolean next = !current;
            if (MonitorSelection.PREF_GLOBAL_DEFAULT_VIRTUAL_SCREEN.equals(prefKey)) {
                MonitorSelection.setGlobalDefaultVirtualScreen(activity, next);
            } else if (HudPreferences.KEY_ENABLE_PERF_OVERLAY.equals(prefKey)) {
                HudPreferences.setEnabled(store, next);
            } else if (StreamLayout.BAR.equals(prefKey)) {
                StreamLayout.syncBarEnabled(store, next);
            } else if ("checkbox_auto_bitrate".equals(prefKey)) {
                SharedPreferences.Editor editor = store.edit().putBoolean(prefKey, next);
                if (!next) {
                    int currentBitrate = PreferenceConfiguration.readPreferences(activity).bitrate;
                    int clamped = Math.max(BITRATE_MIN_KBPS, Math.min(BITRATE_MAX_KBPS, currentBitrate));
                    editor.putInt("seekbar_bitrate_kbps", clamped);
                }
                editor.apply();
            } else {
                store.edit().putBoolean(prefKey, next).apply();
            }
            if ("checkbox_smart_display".equals(prefKey)) {
                PreferenceConfiguration.noteDisplaySettingsChanged(activity);
            }
            refresh(true);
        });

        card.addView(line, new LayoutParams(-1, -2));
        switchBindings.add(new SwitchRowBinding(line, toggle, titleRes, prefKey, defaultVal));
        if (rowOut != null) {
            rowOut[0] = line;
        }
        if (showBottomDivider) {
            addDivider(card);
        }
        return toggle;
    }

    private static boolean readSwitchValue(SharedPreferences store, String prefKey, boolean defaultVal) {
        return streamLayoutSwitchState(store, prefKey, defaultVal);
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

            // Keep 4-tab bar visible on both phone portrait and tablet Bento
            filterBarWrap.setVisibility(VISIBLE);
            applyFilterVisibility();
        }
        if (measuredWidth > 0) {
            int colWidth = wide ? Math.max(0, (measuredWidth - columnGap) / 2) : measuredWidth;
            boolean wantResStacked = colWidth < dp(390);
            if (wantResStacked != resStacked) {
                resStacked = wantResStacked;
                applyInlineRowOrientation(resWrap, resLabel, resScroll, resStacked);
            }
            boolean wantFpsStacked = colWidth < dp(390);
            if (wantFpsStacked != fpsStacked) {
                fpsStacked = wantFpsStacked;
                applyFpsRowOrientation(fpsStacked);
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

    private void applyFpsRowOrientation(boolean stacked) {
        fpsWrap.setOrientation(stacked ? VERTICAL : HORIZONTAL);
        fpsWrap.setGravity(stacked ? Gravity.START : Gravity.CENTER_VERTICAL);
        fpsLabel.setLayoutParams(stacked ? new LayoutParams(-1, -2) : new LayoutParams(-2, -2));
        LayoutParams trackLp = stacked ? new LayoutParams(-1, -2) : new LayoutParams(0, -2, 1f);
        trackLp.topMargin = stacked ? dp(6) : 0;
        trackLp.setMarginStart(stacked ? 0 : dp(10));
        fpsTrackRow.setLayoutParams(trackLp);
    }

    private static List<Integer> compactFpsPresets(List<Integer> supported) {
        if (supported == null || supported.isEmpty()) return Arrays.asList(30, 60, 90, 120);
        int[] preferred = {30, 60, 90, 120, 144};
        List<Integer> compact = new ArrayList<>();
        for (int candidate : preferred) {
            if (supported.contains(candidate) && compact.size() < 4) {
                compact.add(candidate);
            }
        }
        if (compact.isEmpty()) {
            for (int i = 0; i < Math.min(4, supported.size()); i++) {
                compact.add(supported.get(i));
            }
        }
        return compact;
    }

    private void updateFpsOptions(List<Integer> options) {
        if (options.equals(shownFpsOptions)) {
            return;
        }
        shownFpsOptions.clear();
        shownFpsOptions.addAll(options);
        quickFpsChips.clear();
        fpsTrack.removeAllViews();
        for (int fps : options) {
            Button chip = createSegmentButton(String.valueOf(fps));
            chip.setOnClickListener(v -> {
                MonitorSelection.applyGlobalStreamFps(activity, fps);
                PreferenceConfiguration.noteDisplaySettingsChanged(activity);
                refresh(true);
            });
            fpsTrack.addView(chip, new LayoutParams(-2, -2));
            quickFpsChips.add(chip);
        }
    }

    /** Standalone picker using the same choices, labels and row styling as the in-stream sheet. */
    private void showFrameRateDialog() {
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(activity);
        List<Integer> rates = StreamFrameRateChoices.forSettings(activity, prefs);
        if (rates.isEmpty()) {
            return;
        }
        int selected = rates.indexOf(prefs.fps);

        LinearLayout body = new LinearLayout(activity);
        body.setOrientation(VERTICAL);
        body.setPaddingRelative(dp(16), 0, dp(16), dp(14));

        TextView explanation = label(14f, R.color.home_muted);
        explanation.setText(R.string.stream_device_frame_rate_explained);
        explanation.setPaddingRelative(dp(4), 0, dp(4), dp(10));
        body.addView(explanation, new LayoutParams(-1, -2));

        ScrollView scroll = new ScrollView(activity);
        LinearLayout options = new LinearLayout(activity);
        options.setOrientation(VERTICAL);
        scroll.addView(options, new ScrollView.LayoutParams(-1, -2));
        int availableHeight = activity.getWindow().getDecorView().getHeight();
        if (availableHeight <= 0) availableHeight = getResources().getDisplayMetrics().heightPixels;
        int listHeight = Math.min(dp(Math.min(rates.size(), 6) * 48),
                Math.max(dp(96), availableHeight - dp(160)));
        body.addView(scroll, new LayoutParams(-1, listHeight));

        TouchDialog builder = new TouchDialog(activity).setTitle(R.string.session_fps);
        builder.setView(body);
        AlertDialog dialog = builder.create();
        for (int position = 0; position < rates.size(); position++) {
            final int index = position;
            boolean current = index == selected;
            Button option = new Button(activity);
            option.setAllCaps(false);
            option.setText(activity.getString(R.string.stream_mode_fps, rates.get(index)));
            option.setTextSize(16);
            option.setTextColor(ContextCompat.getColor(activity, R.color.home_ink));
            option.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
            option.setMinHeight(dp(48));
            option.setPaddingRelative(dp(14), dp(6), dp(14), dp(6));
            option.setStateListAnimator(null);
            option.setBackgroundResource(R.drawable.bg_stream_mode_choice);
            option.setBackgroundTintList(null);
            option.setSelected(current);
            if (current) {
                option.setCompoundDrawablesRelativeWithIntrinsicBounds(0, 0, R.drawable.detail_checked_mark, 0);
            }
            option.setOnClickListener(view -> {
                dialog.dismiss();
                if (!current) {
                    MonitorSelection.applyGlobalStreamFps(activity, rates.get(index));
                    PreferenceConfiguration.noteDisplaySettingsChanged(activity);
                    refresh(true);
                }
            });
            options.addView(option, new LayoutParams(-1, -2));
        }
        dialog.show();
        dialog.getWindow().setBackgroundDrawableResource(R.drawable.bg_detail_sheet);
        View initial = options.getChildAt(Math.max(selected, 0));
        if (initial != null && (!initial.isInTouchMode() || selected >= 0)) {
            if (!initial.isInTouchMode()) initial.requestFocus();
            else initial.post(() -> {
                if (initial.getBottom() > scroll.getHeight()) {
                    scroll.scrollTo(0, initial.getBottom() - scroll.getHeight());
                }
            });
        }
    }

    private void showCustomResolutionDialog() {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(activity);
        String cur = prefs.getString("list_resolution", "1920x1080");
        int[] parsed = PreferenceConfiguration.parseResolutionString(cur);
        int initW = parsed != null ? parsed[0] : 1920;
        int initH = parsed != null ? parsed[1] : 1080;

        LinearLayout box = new LinearLayout(activity);
        box.setOrientation(HORIZONTAL);
        box.setGravity(Gravity.CENTER_VERTICAL);
        box.setPadding(dp(20), dp(16), dp(20), dp(8));

        android.widget.EditText wInput = new android.widget.EditText(activity);
        wInput.setInputType(android.text.InputType.TYPE_CLASS_NUMBER);
        wInput.setHint("320–8192");
        wInput.setText(String.valueOf(initW));
        wInput.setGravity(Gravity.CENTER);

        TextView times = label(16f, R.color.piulink_text_secondary);
        times.setText("  ×  ");

        android.widget.EditText hInput = new android.widget.EditText(activity);
        hInput.setInputType(android.text.InputType.TYPE_CLASS_NUMBER);
        hInput.setHint("240–8192");
        hInput.setText(String.valueOf(initH));
        hInput.setGravity(Gravity.CENTER);

        box.addView(wInput, new LayoutParams(0, -2, 1f));
        box.addView(times, new LayoutParams(-2, -2));
        box.addView(hInput, new LayoutParams(0, -2, 1f));

        new TouchDialog(activity)
                .setTitle(R.string.settings_custom_res_title)
                .setMessage(R.string.settings_custom_res_message)
                .setView(box)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(android.R.string.ok, (d, which) -> {
                    String candidate = wInput.getText().toString().trim() + "x" + hInput.getText().toString().trim();
                    if (PreferenceConfiguration.parseResolutionString(candidate) == null) {
                        android.widget.Toast.makeText(activity,
                                R.string.settings_custom_res_message,
                                android.widget.Toast.LENGTH_SHORT).show();
                        return;
                    }
                    prefs.edit()
                            .putBoolean("checkbox_smart_display", false)
                            .putString("list_resolution", candidate)
                            .apply();
                    PreferenceConfiguration.noteDisplaySettingsChanged(activity);
                    refresh(true);
                })
                .show();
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
            MonitorSelection.applyGlobalStreamFps(activity, fps);
            PreferenceConfiguration.noteDisplaySettingsChanged(activity);
            refresh(true);
        });
        builder.show();
    }

    private int dp(int value) { return Math.round(value * getResources().getDisplayMetrics().density); }
}
