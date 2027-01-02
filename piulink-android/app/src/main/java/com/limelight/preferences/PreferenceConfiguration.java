package com.limelight.preferences;

import android.content.Context;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.os.Build;
import android.preference.PreferenceManager;
import com.limelight.R;
import android.view.Display;
import android.view.WindowManager;

import com.limelight.HudPreferences;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.piulink.ShortcutRailConfiguration;

import java.util.Set;

public class PreferenceConfiguration {
    public enum FormatOption {
        AUTO,
        FORCE_AV1,
        FORCE_HEVC,
        FORCE_H264,
    };

    public enum AnalogStickForScrolling {
        NONE,
        RIGHT,
        LEFT
    }

    private static final String LEGACY_RES_FPS_PREF_STRING = "list_resolution_fps";
    private static final String LEGACY_ENABLE_51_SURROUND_PREF_STRING = "checkbox_51_surround";

    static final String RESOLUTION_PREF_STRING = "list_resolution";
    static final String FPS_PREF_STRING = "list_fps";
    static final String BITRATE_PREF_STRING = "seekbar_bitrate_kbps";
    static final String AUTO_BITRATE_PREF_STRING = "checkbox_auto_bitrate";
    static final String CONTENT_ADAPTIVE_ENCODING_PREF_STRING = "checkbox_content_adaptive_encoding";
    static final String AUTO_BITRATE_MODE_PREF_STRING = "list_auto_bitrate_mode";
    private static final String DISPLAY_SETTINGS_REVISION = "display_settings_revision";
    private static final String SMART_DISPLAY_PREF_STRING = "checkbox_smart_display";
    static final String SAVE_METERED_DATA_PREF_STRING = "checkbox_save_metered_data";
    private static final String BITRATE_PREF_OLD_STRING = "seekbar_bitrate";
    private static final String STRETCH_PREF_STRING = "checkbox_stretch_video";
    private static final String SOPS_PREF_STRING = "checkbox_enable_sops";
    private static final String DISABLE_TOASTS_PREF_STRING = "checkbox_disable_warnings";
    private static final String HOST_AUDIO_PREF_STRING = "checkbox_host_audio";
    private static final String DEADZONE_PREF_STRING = "seekbar_deadzone";
    private static final String OSC_OPACITY_PREF_STRING = "seekbar_osc_opacity";
    private static final String LANGUAGE_PREF_STRING = "list_languages";
    private static final String SMALL_ICONS_PREF_STRING = "checkbox_small_icon_mode";
    private static final String MULTI_CONTROLLER_PREF_STRING = "checkbox_multi_controller";
    static final String AUDIO_CONFIG_PREF_STRING = "list_audio_config";
    private static final String USB_DRIVER_PREF_SRING = "checkbox_usb_driver";
    private static final String VIDEO_FORMAT_PREF_STRING = "video_format";
    private static final String ONSCREEN_CONTROLLER_PREF_STRING = "checkbox_show_onscreen_controls";
    private static final String ONLY_L3_R3_PREF_STRING = "checkbox_only_show_L3R3";
    private static final String SHOW_GUIDE_BUTTON_PREF_STRING = "checkbox_show_guide_button";
    private static final String LEGACY_DISABLE_FRAME_DROP_PREF_STRING = "checkbox_disable_frame_drop";
    private static final String ENABLE_HDR_PREF_STRING = "checkbox_enable_hdr";
    private static final String ENABLE_PIP_PREF_STRING = "checkbox_enable_pip";
    private static final String ENABLE_PERF_OVERLAY_STRING = HudPreferences.KEY_ENABLE_PERF_OVERLAY;
    private static final String BIND_ALL_USB_STRING = "checkbox_usb_bind_all";
    private static final String MOUSE_EMULATION_STRING = "checkbox_mouse_emulation";
    private static final String ANALOG_SCROLLING_PREF_STRING = "analog_scrolling";
    private static final String MOUSE_NAV_BUTTONS_STRING = "checkbox_mouse_nav_buttons";
    public static final String UNLOCK_FPS_STRING = "checkbox_unlock_fps";
    private static final String VIBRATE_OSC_PREF_STRING = "checkbox_vibrate_osc";
    private static final String VIBRATE_FALLBACK_PREF_STRING = "checkbox_vibrate_fallback";
    private static final String VIBRATE_FALLBACK_STRENGTH_PREF_STRING = "seekbar_vibrate_fallback_strength";
    private static final String FLIP_FACE_BUTTONS_PREF_STRING = "checkbox_flip_face_buttons";
    private static final String TOUCHSCREEN_TRACKPAD_PREF_STRING = "checkbox_touchscreen_trackpad";
    private static final String LATENCY_TOAST_PREF_STRING = "checkbox_enable_post_stream_toast";
    private static final String FRAME_PACING_PREF_STRING = "frame_pacing";
    private static final String ABSOLUTE_MOUSE_MODE_PREF_STRING = "checkbox_absolute_mouse_mode";
    private static final String LOCAL_CURSOR_PREF_STRING = "checkbox_local_cursor";
    public static final String GYRO_MOUSE_PREF_STRING = "checkbox_gyro_mouse";
    public static final String GYRO_MOUSE_SENSITIVITY_PREF_STRING = "seekbar_gyro_mouse_sensitivity";
    public static final String GYRO_MOUSE_INVERT_X_PREF_STRING = "checkbox_gyro_mouse_invert_x";
    public static final String GYRO_MOUSE_INVERT_Y_PREF_STRING = "checkbox_gyro_mouse_invert_y";
    private static final String ENABLE_AUDIO_FX_PREF_STRING = "checkbox_enable_audiofx";
    private static final String REDUCE_REFRESH_RATE_PREF_STRING = "checkbox_reduce_refresh_rate";
    private static final String FULL_RANGE_PREF_STRING = "checkbox_full_range";
    private static final String GAMEPAD_TOUCHPAD_AS_MOUSE_PREF_STRING = "checkbox_gamepad_touchpad_as_mouse";
    private static final String GAMEPAD_MOTION_SENSORS_PREF_STRING = "checkbox_gamepad_motion_sensors";
    private static final String GAMEPAD_MOTION_FALLBACK_PREF_STRING = "checkbox_gamepad_motion_fallback";
    private static final String KEYBOARD_INTERCEPTOR_PREF_STRING = "checkbox_keyboard_interceptor";
    private static final String EXTERNAL_KEYBOARD_ESC_PASSTHROUGH_PREF_STRING = "checkbox_external_keyboard_esc_passthrough";
    private static final String SHORTCUT_RAIL_ENABLED_PREF_STRING = "checkbox_shortcut_rail";
    private static final String SHORTCUT_RAIL_ACTIONS_PREF_STRING = "multiselect_shortcut_rail_actions";
    public static final String RENDEZVOUS_SERVERS_PREF_STRING = "rendezvous_servers";

    static final String DEFAULT_RESOLUTION = "1920x1080";
    static final String DEFAULT_FPS = "60";
    private static final boolean DEFAULT_STRETCH = false;
    private static final boolean DEFAULT_AUTO_BITRATE = true;
    private static final boolean DEFAULT_SMART_DISPLAY = true;
    private static final boolean DEFAULT_SAVE_METERED_DATA = false;
    private static final boolean DEFAULT_SOPS = true;
    private static final boolean DEFAULT_DISABLE_TOASTS = false;
    private static final boolean DEFAULT_HOST_AUDIO = false;
    private static final int DEFAULT_DEADZONE = 7;
    private static final int DEFAULT_OPACITY = 90;
    public static final String DEFAULT_LANGUAGE = "default";
    private static final boolean DEFAULT_MULTI_CONTROLLER = true;
    private static final boolean DEFAULT_USB_DRIVER = true;
    private static final String DEFAULT_VIDEO_FORMAT = "auto";

    private static final boolean ONSCREEN_CONTROLLER_DEFAULT = false;
    private static final boolean ONLY_L3_R3_DEFAULT = false;
    private static final boolean SHOW_GUIDE_BUTTON_DEFAULT = true;
    private static final boolean DEFAULT_ENABLE_HDR = false;
    private static final boolean DEFAULT_ENABLE_PIP = true;
    private static final boolean DEFAULT_ENABLE_PERF_OVERLAY = false;
    private static final boolean DEFAULT_BIND_ALL_USB = false;
    private static final boolean DEFAULT_MOUSE_EMULATION = true;
    private static final String DEFAULT_ANALOG_STICK_FOR_SCROLLING = "right";
    private static final boolean DEFAULT_MOUSE_NAV_BUTTONS = false;
    private static final boolean DEFAULT_UNLOCK_FPS = false;
    private static final boolean DEFAULT_VIBRATE_OSC = true;
    private static final boolean DEFAULT_VIBRATE_FALLBACK = false;
    private static final int DEFAULT_VIBRATE_FALLBACK_STRENGTH = 100;
    private static final boolean DEFAULT_FLIP_FACE_BUTTONS = false;
    private static final boolean DEFAULT_TOUCHSCREEN_TRACKPAD = true;
    private static final String DEFAULT_AUDIO_CONFIG = "2"; // Stereo
    private static final boolean DEFAULT_LATENCY_TOAST = false;
    private static final String DEFAULT_FRAME_PACING = "latency";
    private static final boolean DEFAULT_ABSOLUTE_MOUSE_MODE = false;
    private static final boolean DEFAULT_LOCAL_CURSOR = false;
    private static final boolean DEFAULT_ENABLE_GYRO_MOUSE = false;
    public static final int DEFAULT_GYRO_MOUSE_SENSITIVITY = 150;
    private static final boolean DEFAULT_GYRO_MOUSE_INVERT_X = false;
    private static final boolean DEFAULT_GYRO_MOUSE_INVERT_Y = false;
    private static final boolean DEFAULT_ENABLE_AUDIO_FX = false;
    private static final boolean DEFAULT_REDUCE_REFRESH_RATE = false;
    private static final boolean DEFAULT_FULL_RANGE = false;
    private static final boolean DEFAULT_GAMEPAD_TOUCHPAD_AS_MOUSE = false;
    private static final boolean DEFAULT_GAMEPAD_MOTION_SENSORS = true;
    private static final boolean DEFAULT_GAMEPAD_MOTION_FALLBACK = false;
    private static final boolean DEFAULT_KEYBOARD_INTERCEPTOR = false;
    private static final boolean DEFAULT_EXTERNAL_KEYBOARD_ESC_PASSTHROUGH = true;
    private static final boolean DEFAULT_SHORTCUT_RAIL_ENABLED = true;

    public static final int FRAME_PACING_MIN_LATENCY = 0;
    public static final int FRAME_PACING_BALANCED = 1;
    public static final int FRAME_PACING_CAP_FPS = 2;
    public static final int FRAME_PACING_MAX_SMOOTHNESS = 3;

    public static final String RES_360P = "640x360";
    public static final String RES_480P = "854x480";
    public static final String RES_720P = "1280x720";
    public static final String RES_1080P = "1920x1080";
    public static final String RES_1440P = "2560x1440";
    public static final String RES_4K = "3840x2160";
    public static final String RES_NATIVE = "Native";

    private static final int FREE_MAX_LONG_EDGE = 1920;
    private static final int FREE_MAX_SHORT_EDGE = 1080;

    public int width, height, fps;
    public int bitrate;
    public boolean autoBitrate;
    public boolean contentAdaptiveEncoding;
    public String autoBitrateMode;
    public boolean smartDisplay;
    public boolean saveDataOnMeteredNetwork;
    public FormatOption videoFormat;
    public boolean preferAv1ForAuto;
    public int deadzonePercentage;
    public int oscOpacity;
    public boolean stretchVideo, enableSops, playHostAudio, disableWarnings;
    public boolean keyboardInterceptor;
    public boolean externalKeyboardEscPassThrough;
    public boolean shortcutRailEnabled;
    public Set<String> shortcutRailActions;
    public String language;
    public String rendezvousServers;
    public String hostGamepadMode;
    public String requestedMicrophoneBackend;
    public boolean smallIconMode, multiController, usbDriver, flipFaceButtons;
    public boolean onscreenController;
    public boolean oscRightStickMouseLook;
    public boolean nativeMultiTouch;
    public boolean onlyL3R3;
    public boolean showGuideButton;
    public boolean enableHdr;
    public boolean enablePip;
    public volatile boolean enablePerfOverlay;
    public boolean enableLatencyToast;
    public boolean bindAllUsb;
    public boolean mouseEmulation;
    public AnalogStickForScrolling analogStickForScrolling;
    public boolean mouseNavButtons;
    public boolean unlockFps;
    public boolean vibrateOsc;
    public boolean vibrateFallbackToDevice;
    public int vibrateFallbackToDeviceStrength;
    public boolean autoTextKeyboard;
    public boolean touchscreenTrackpad;
    public static final String TOUCHPAD_SPEED_PREF = "list_touchpad_pointer_speed";
    public int touchpadSpeedPercent;
    public MoonBridge.AudioConfiguration audioConfiguration;
    public int framePacing;
    public boolean absoluteMouseMode;
    public boolean localCursor;
    public boolean enableGyroMouse;
    public int gyroMouseSensitivity;
    public boolean gyroMouseInvertX;
    public boolean gyroMouseInvertY;
    public boolean enableAudioFx;
    public boolean reduceRefreshRate;
    public boolean fullRange;
    public boolean gamepadMotionSensors;
    public boolean gamepadTouchpadAsMouse;
    public boolean gamepadMotionSensorsFallbackToDevice;

    public static boolean usePortraitStream(int width, int height, boolean television) {
        return !television && width > 0 && height > width;
    }

    public static boolean isNativeResolution(int width, int height) {
        // It's not a native resolution if it matches an existing resolution option
        if (width == 640 && height == 360) {
            return false;
        }
        else if (width == 854 && height == 480) {
            return false;
        }
        else if (width == 1280 && height == 720) {
            return false;
        }
        else if (width == 1920 && height == 1080) {
            return false;
        }
        else if (width == 2560 && height == 1440) {
            return false;
        }
        else if (width == 3840 && height == 2160) {
            return false;
        }

        return true;
    }

    // If we have a screen that has semi-square dimensions, we may want to change our behavior
    // to allow any orientation and vertical+horizontal resolutions.
    public static boolean isSquarishScreen(int width, int height) {
        float longDim = Math.max(width, height);
        float shortDim = Math.min(width, height);

        // We just put the arbitrary cutoff for a square-ish screen at 1.3
        return longDim / shortDim < 1.3f;
    }

    public static boolean isSquarishScreen(Display display) {
        int width, height;

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            width = display.getMode().getPhysicalWidth();
            height = display.getMode().getPhysicalHeight();
        }
        else {
            width = display.getWidth();
            height = display.getHeight();
        }

        return isSquarishScreen(width, height);
    }

    private static String convertFromLegacyResolutionString(String resString) {
        if (resString.equalsIgnoreCase("360p")) {
            return RES_360P;
        }
        else if (resString.equalsIgnoreCase("480p")) {
            return RES_480P;
        }
        else if (resString.equalsIgnoreCase("720p")) {
            return RES_720P;
        }
        else if (resString.equalsIgnoreCase("1080p")) {
            return RES_1080P;
        }
        else if (resString.equalsIgnoreCase("1440p")) {
            return RES_1440P;
        }
        else if (resString.equalsIgnoreCase("4K")) {
            return RES_4K;
        }
        else {
            // Should be unreachable
            return RES_720P;
        }
    }

    public static int[] parseResolutionString(String resString) {
        if (resString == null) {
            return null;
        }
        String trimmed = resString.trim();
        int sep = trimmed.indexOf('x');
        if (sep <= 0 || sep != trimmed.lastIndexOf('x') || sep >= trimmed.length() - 1) {
            return null;
        }
        try {
            int w = Integer.parseInt(trimmed.substring(0, sep).trim());
            int h = Integer.parseInt(trimmed.substring(sep + 1).trim());
            if (w < 320 || w > 8192 || h < 240 || h > 8192 || (w & 1) != 0 || (h & 1) != 0) {
                return null;
            }
            return new int[] { w, h };
        } catch (NumberFormatException ignored) {
            return null;
        }
    }

    private static int getWidthFromResolutionString(String resString) {
        int[] parsed = parseResolutionString(resString);
        if (parsed != null) {
            return parsed[0];
        }
        try {
            return Math.max(320, Math.min(8192, Integer.parseInt(resString.split("x")[0].trim()) & ~1));
        } catch (Exception ignored) {
            return 1920;
        }
    }

    private static int getHeightFromResolutionString(String resString) {
        int[] parsed = parseResolutionString(resString);
        if (parsed != null) {
            return parsed[1];
        }
        try {
            return Math.max(240, Math.min(8192, Integer.parseInt(resString.split("x")[1].trim()) & ~1));
        } catch (Exception ignored) {
            return 1080;
        }
    }

    private static int roundDownToEven(int value) {
        return Math.max(2, value & ~1);
    }

    static int[] calculateSmartDisplayResolution(int physicalWidth, int physicalHeight) {
        int longEdge = roundDownToEven(Math.max(physicalWidth, physicalHeight));
        int shortEdge = roundDownToEven(Math.min(physicalWidth, physicalHeight));
        return new int[] { longEdge, shortEdge };
    }

    private static void applySmartDisplayResolution(Context context, PreferenceConfiguration config) {
        WindowManager windowManager = (WindowManager)context.getSystemService(Context.WINDOW_SERVICE);
        if (windowManager == null) {
            return;
        }

        Display display = windowManager.getDefaultDisplay();
        int physicalWidth;
        int physicalHeight;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            Display.Mode mode = display.getMode();
            physicalWidth = mode.getPhysicalWidth();
            physicalHeight = mode.getPhysicalHeight();
        }
        else {
            physicalWidth = display.getWidth();
            physicalHeight = display.getHeight();
        }

        int[] resolution = calculateSmartDisplayResolution(physicalWidth, physicalHeight);
        config.width = resolution[0];
        config.height = resolution[1];
    }

    private static String getResolutionString(int width, int height) {
        switch (height) {
            case 360:
                return RES_360P;
            case 480:
                return RES_480P;
            default:
            case 720:
                return RES_720P;
            case 1080:
                return RES_1080P;
            case 1440:
                return RES_1440P;
            case 2160:
                return RES_4K;
        }
    }

    public static int getDefaultBitrate(String resString, String fpsString) {
        int width = getWidthFromResolutionString(resString);
        int height = getHeightFromResolutionString(resString);
        int fps = Integer.parseInt(fpsString);

        // This logic is shamelessly stolen from Moonlight Qt:
        // https://github.com/moonlight-stream/moonlight-qt/blob/master/app/settings/streamingpreferences.cpp

        // Don't scale bitrate linearly beyond 60 FPS. It's definitely not a linear
        // bitrate increase for frame rate once we get to values that high.
        double frameRateFactor = (fps <= 60 ? fps : (Math.sqrt(fps / 60.f) * 60.f)) / 30.f;

        // TODO: Collect some empirical data to see if these defaults make sense.
        // We're just using the values that the Shield used, as we have for years.
        int[] pixelVals = {
            640 * 360,
            854 * 480,
            1280 * 720,
            1920 * 1080,
            2560 * 1440,
            3840 * 2160,
            -1,
        };
        int[] factorVals = {
            1,
            2,
            5,
            10,
            20,
            40,
            -1
        };

        // Calculate the resolution factor by linear interpolation of the resolution table
        float resolutionFactor;
        int pixels = width * height;
        for (int i = 0; ; i++) {
            if (pixels == pixelVals[i]) {
                // We can bail immediately for exact matches
                resolutionFactor = factorVals[i];
                break;
            }
            else if (pixels < pixelVals[i]) {
                if (i == 0) {
                    // Never go below the lowest resolution entry
                    resolutionFactor = factorVals[i];
                }
                else {
                    // Interpolate between the entry greater than the chosen resolution (i) and the entry less than the chosen resolution (i-1)
                    resolutionFactor = ((float)(pixels - pixelVals[i-1]) / (pixelVals[i] - pixelVals[i-1])) * (factorVals[i] - factorVals[i-1]) + factorVals[i-1];
                }
                break;
            }
            else if (pixelVals[i] == -1) {
                // Never go above the highest resolution entry
                resolutionFactor = factorVals[i-1];
                break;
            }
        }

        return (int)Math.round(resolutionFactor * frameRateFactor) * 1000;
    }

    public static boolean getDefaultSmallMode(Context context) {
        PackageManager manager = context.getPackageManager();
        if (manager != null) {
            // TVs shouldn't use small mode by default
            if (manager.hasSystemFeature(PackageManager.FEATURE_TELEVISION)) {
                return false;
            }

            // API 21 uses LEANBACK instead of TELEVISION
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP_MR1) {
                if (manager.hasSystemFeature(PackageManager.FEATURE_LEANBACK)) {
                    return false;
                }
            }
        }

        // Use small mode on anything smaller than a 7" tablet
        return context.getResources().getConfiguration().smallestScreenWidthDp < 500;
    }

    public static int getDefaultBitrate(Context context) {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        return getDefaultBitrate(
                prefs.getString(RESOLUTION_PREF_STRING, DEFAULT_RESOLUTION),
                prefs.getString(FPS_PREF_STRING, DEFAULT_FPS));
    }

    public static String displaySettingsRevision(Context context) {
        return PreferenceManager.getDefaultSharedPreferences(context).getString(DISPLAY_SETTINGS_REVISION, "");
    }

    public static void noteDisplaySettingsChanged(Context context) {
        PreferenceManager.getDefaultSharedPreferences(context).edit()
                .putString(DISPLAY_SETTINGS_REVISION, java.util.UUID.randomUUID().toString()).apply();
    }

    public static void restoreDisplaySettingsRevision(Context context, String revision) {
        SharedPreferences.Editor editor = PreferenceManager.getDefaultSharedPreferences(context).edit();
        if (revision == null || revision.isEmpty()) {
            editor.remove(DISPLAY_SETTINGS_REVISION);
        } else {
            editor.putString(DISPLAY_SETTINGS_REVISION, revision);
        }
        editor.apply();
    }

    private static FormatOption parseVideoFormat(String str) {
        if ("forceav1".equals(str)) {
            return FormatOption.FORCE_AV1;
        }
        else if ("forceh265".equals(str)) {
            return FormatOption.FORCE_HEVC;
        }
        else if ("neverh265".equals(str)) {
            return FormatOption.FORCE_H264;
        }
        else {
            return FormatOption.AUTO;
        }
    }

    private static FormatOption getVideoFormatValue(Context context) {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        return parseVideoFormat(prefs.getString(VIDEO_FORMAT_PREF_STRING, DEFAULT_VIDEO_FORMAT));
    }

    private static int getFramePacingValue(Context context) {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);

        // Migrate legacy never drop frames option to the new location
        if (prefs.contains(LEGACY_DISABLE_FRAME_DROP_PREF_STRING)) {
            boolean legacyNeverDropFrames = prefs.getBoolean(LEGACY_DISABLE_FRAME_DROP_PREF_STRING, false);
            prefs.edit()
                    .remove(LEGACY_DISABLE_FRAME_DROP_PREF_STRING)
                    .putString(FRAME_PACING_PREF_STRING, legacyNeverDropFrames ? "balanced" : "latency")
                    .apply();
        }

        String str = prefs.getString(FRAME_PACING_PREF_STRING, DEFAULT_FRAME_PACING);
        if (str.equals("latency")) {
            return FRAME_PACING_MIN_LATENCY;
        }
        else if (str.equals("balanced")) {
            return FRAME_PACING_BALANCED;
        }
        else if (str.equals("cap-fps")) {
            return FRAME_PACING_CAP_FPS;
        }
        else if (str.equals("smoothness")) {
            return FRAME_PACING_MAX_SMOOTHNESS;
        }
        else {
            // Should never get here
            return FRAME_PACING_MIN_LATENCY;
        }
    }

    private static AnalogStickForScrolling getAnalogStickForScrollingValue(Context context) {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);

        String str = prefs.getString(ANALOG_SCROLLING_PREF_STRING, DEFAULT_ANALOG_STICK_FOR_SCROLLING);
        if (str.equals("right")) {
            return AnalogStickForScrolling.RIGHT;
        }
        else if (str.equals("left")) {
            return AnalogStickForScrolling.LEFT;
        }
        else {
            return AnalogStickForScrolling.NONE;
        }
    }

    public static String getAudioConfigurationLabel(Context context) {
        String value = PreferenceManager.getDefaultSharedPreferences(context).getString(AUDIO_CONFIG_PREF_STRING, DEFAULT_AUDIO_CONFIG);
        int index = java.util.Arrays.asList(context.getResources().getStringArray(R.array.audio_config_values)).indexOf(value);
        return context.getResources().getStringArray(R.array.audio_config_names)[Math.max(0, index)];
    }

    public static void setAutomaticBitrateMode(Context context, String mode) {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        if (prefs.getBoolean(AUTO_BITRATE_PREF_STRING, DEFAULT_AUTO_BITRATE) &&
                java.util.Arrays.asList(context.getResources().getStringArray(R.array.auto_bitrate_mode_values)).contains(mode)) {
            prefs.edit().putString(AUTO_BITRATE_MODE_PREF_STRING, mode).apply();
        }
    }

    public static void resetStreamingSettings(Context context) {
        // We consider resolution, FPS, bitrate, HDR, and video format as "streaming settings" here
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        prefs.edit()
                .remove(BITRATE_PREF_STRING)
                .remove(AUTO_BITRATE_PREF_STRING)
                .remove(SAVE_METERED_DATA_PREF_STRING)
                .remove(BITRATE_PREF_OLD_STRING)
                .remove(LEGACY_RES_FPS_PREF_STRING)
                .remove(RESOLUTION_PREF_STRING)
                .remove(FPS_PREF_STRING)
                .putString(DISPLAY_SETTINGS_REVISION, java.util.UUID.randomUUID().toString())
                .remove(VIDEO_FORMAT_PREF_STRING)
                .remove(ENABLE_HDR_PREF_STRING)
                .remove(UNLOCK_FPS_STRING)
                .remove(FULL_RANGE_PREF_STRING)
                .apply();
    }

    public static void completeLanguagePreferenceMigration(Context context) {
        // Put our language option back to default which tells us that we've already migrated it
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        prefs.edit().putString(LANGUAGE_PREF_STRING, DEFAULT_LANGUAGE).apply();
    }

    public static boolean isShieldAtvFirmwareWithBrokenHdr() {
        // This particular Shield TV firmware crashes when using HDR
        // https://www.nvidia.com/en-us/geforce/forums/notifications/comment/155192/
        return Build.MANUFACTURER.equalsIgnoreCase("NVIDIA") &&
                Build.FINGERPRINT.contains("PPR1.180610.011/4079208_2235.1395");
    }

    public void reloadTouchPreferences(Context context) {
        reloadTouchPreferences(context, null);
    }

    public void reloadTouchPreferences(Context context, String hostUuid) {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        touchscreenTrackpad = prefs.getBoolean(TOUCHSCREEN_TRACKPAD_PREF_STRING, DEFAULT_TOUCHSCREEN_TRACKPAD);
        nativeMultiTouch = prefs.getBoolean("checkbox_native_multi_touch", false);
        oscRightStickMouseLook = prefs.getBoolean("checkbox_osc_right_stick_mouse_look", false);
        String speed = prefs.getString(TOUCHPAD_SPEED_PREF, "100");
        String[] supportedSpeeds = context.getResources().getStringArray(R.array.touchpad_pointer_speed_values);
        touchpadSpeedPercent = java.util.Arrays.asList(supportedSpeeds).contains(speed)
                ? Integer.parseInt(speed) : 100;
        absoluteMouseMode = prefs.getBoolean(ABSOLUTE_MOUSE_MODE_PREF_STRING, DEFAULT_ABSOLUTE_MOUSE_MODE);
        enableGyroMouse = prefs.getBoolean(GYRO_MOUSE_PREF_STRING, DEFAULT_ENABLE_GYRO_MOUSE);
        if (hostUuid != null && !hostUuid.trim().isEmpty()
                && HostStreamPreferences.has(context, hostUuid, GYRO_MOUSE_PREF_STRING)) {
            enableGyroMouse = HostStreamPreferences.getBoolean(
                    context, hostUuid, GYRO_MOUSE_PREF_STRING, enableGyroMouse);
        }
        gyroMouseSensitivity = Math.max(20, Math.min(500,
                prefs.getInt(GYRO_MOUSE_SENSITIVITY_PREF_STRING, DEFAULT_GYRO_MOUSE_SENSITIVITY)));
        gyroMouseInvertX = prefs.getBoolean(GYRO_MOUSE_INVERT_X_PREF_STRING, DEFAULT_GYRO_MOUSE_INVERT_X);
        gyroMouseInvertY = prefs.getBoolean(GYRO_MOUSE_INVERT_Y_PREF_STRING, DEFAULT_GYRO_MOUSE_INVERT_Y);
    }

    public float getGyroMouseSensitivityMultiplier() {
        return Math.max(20, Math.min(500, gyroMouseSensitivity)) / 100.0f;
    }

    public static PreferenceConfiguration readPreferences(Context context) {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        // The old observer option is now fast background continuation. Enable the new behavior
        // once on existing installations; users can still turn it off afterwards.
        if (!prefs.getBoolean("piulink_background_stream_v1", false)) {
            prefs.edit().putBoolean(ENABLE_PIP_PREF_STRING, true)
                    .putBoolean("piulink_background_stream_v1", true).apply();
        }
        PreferenceConfiguration config = new PreferenceConfiguration();

        // Migrate legacy preferences to the new locations
        if (prefs.contains(LEGACY_ENABLE_51_SURROUND_PREF_STRING)) {
            if (prefs.getBoolean(LEGACY_ENABLE_51_SURROUND_PREF_STRING, false)) {
                prefs.edit()
                        .remove(LEGACY_ENABLE_51_SURROUND_PREF_STRING)
                        .putString(AUDIO_CONFIG_PREF_STRING, "51")
                        .apply();
            }
        }

        String str = prefs.getString(LEGACY_RES_FPS_PREF_STRING, null);
        if (str != null) {
            if (str.equals("360p30")) {
                config.width = 640;
                config.height = 360;
                config.fps = 30;
            }
            else if (str.equals("360p60")) {
                config.width = 640;
                config.height = 360;
                config.fps = 60;
            }
            else if (str.equals("720p30")) {
                config.width = 1280;
                config.height = 720;
                config.fps = 30;
            }
            else if (str.equals("720p60")) {
                config.width = 1280;
                config.height = 720;
                config.fps = 60;
            }
            else if (str.equals("1080p30")) {
                config.width = 1920;
                config.height = 1080;
                config.fps = 30;
            }
            else if (str.equals("1080p60")) {
                config.width = 1920;
                config.height = 1080;
                config.fps = 60;
            }
            else if (str.equals("4K30")) {
                config.width = 3840;
                config.height = 2160;
                config.fps = 30;
            }
            else if (str.equals("4K60")) {
                config.width = 3840;
                config.height = 2160;
                config.fps = 60;
            }
            else {
                // Should never get here
                config.width = 1280;
                config.height = 720;
                config.fps = 60;
            }

            prefs.edit()
                    .remove(LEGACY_RES_FPS_PREF_STRING)
                    .putString(RESOLUTION_PREF_STRING, getResolutionString(config.width, config.height))
                    .putString(FPS_PREF_STRING, ""+config.fps)
                    .apply();
        }
        else {
            // Use the new preference location
            String resStr = prefs.getString(RESOLUTION_PREF_STRING, PreferenceConfiguration.DEFAULT_RESOLUTION);

            // Convert legacy resolution strings to the new style
            if (!resStr.contains("x")) {
                resStr = PreferenceConfiguration.convertFromLegacyResolutionString(resStr);
                prefs.edit().putString(RESOLUTION_PREF_STRING, resStr).apply();
            }

            config.width = PreferenceConfiguration.getWidthFromResolutionString(resStr);
            config.height = PreferenceConfiguration.getHeightFromResolutionString(resStr);
            try {
                config.fps = Integer.parseInt(prefs.getString(FPS_PREF_STRING, PreferenceConfiguration.DEFAULT_FPS));
            } catch (NumberFormatException ignored) {
                config.fps = Integer.parseInt(PreferenceConfiguration.DEFAULT_FPS);
            }
        }

        if (!prefs.contains(SMALL_ICONS_PREF_STRING)) {
            // We need to write small icon mode's default to disk for the settings page to display
            // the current state of the option properly
            prefs.edit().putBoolean(SMALL_ICONS_PREF_STRING, getDefaultSmallMode(context)).apply();
        }

        if (!prefs.contains(GAMEPAD_MOTION_SENSORS_PREF_STRING) && Build.VERSION.SDK_INT == Build.VERSION_CODES.S) {
            // Android 12 has a nasty bug that causes crashes when the app touches the InputDevice's
            // associated InputDeviceSensorManager (just calling getSensorManager() is enough).
            // As a workaround, we will override the default value for the gamepad motion sensor
            // option to disabled on Android 12 to reduce the impact of this bug.
            // https://cs.android.com/android/_/android/platform/frameworks/base/+/8970010a5e9f3dc5c069f56b4147552accfcbbeb
            prefs.edit().putBoolean(GAMEPAD_MOTION_SENSORS_PREF_STRING, false).apply();
        }

        // Smart display is a start-of-session negotiation. Keep the user's manual resolution in
        // preferences, but request this client's physical pixel size whenever automatic matching
        // is enabled. Sunshine receives this mode in /launch and applies it to the selected VDD.
        config.smartDisplay = prefs.getBoolean(SMART_DISPLAY_PREF_STRING, DEFAULT_SMART_DISPLAY);
        if (config.smartDisplay) {
            applySmartDisplayResolution(context, config);
        }

        // This must happen after smart display resolution selection so first-run automatic bitrate
        // is calculated for the resolution that will actually be requested from Sunshine.
        config.bitrate = prefs.getInt(BITRATE_PREF_STRING, prefs.getInt(BITRATE_PREF_OLD_STRING, 0) * 1000);
        if (config.bitrate == 0) {
            config.bitrate = getDefaultBitrate(config.width + "x" + config.height, "" + config.fps);
        }
        config.autoBitrate = prefs.getBoolean(AUTO_BITRATE_PREF_STRING, DEFAULT_AUTO_BITRATE);
        // Fixed bitrate mode disables Host content-driven bitrate changes even
        // for users who had enabled the old setting previously.
        config.contentAdaptiveEncoding = false;
        config.autoBitrateMode = prefs.getString(AUTO_BITRATE_MODE_PREF_STRING, "balanced");
        config.saveDataOnMeteredNetwork = prefs.getBoolean(
                SAVE_METERED_DATA_PREF_STRING, DEFAULT_SAVE_METERED_DATA);

        String audioConfig = prefs.getString(AUDIO_CONFIG_PREF_STRING, DEFAULT_AUDIO_CONFIG);
        if (audioConfig.equals("71")) {
            config.audioConfiguration = MoonBridge.AUDIO_CONFIGURATION_71_SURROUND;
        }
        else if (audioConfig.equals("51")) {
            config.audioConfiguration = MoonBridge.AUDIO_CONFIGURATION_51_SURROUND;
        }
        else /* if (audioConfig.equals("2")) */ {
            config.audioConfiguration = MoonBridge.AUDIO_CONFIGURATION_STEREO;
        }

        config.videoFormat = getVideoFormatValue(context);
        config.framePacing = getFramePacingValue(context);

        config.analogStickForScrolling = getAnalogStickForScrollingValue(context);

        config.deadzonePercentage = prefs.getInt(DEADZONE_PREF_STRING, DEFAULT_DEADZONE);

        config.oscOpacity = prefs.getInt(OSC_OPACITY_PREF_STRING, DEFAULT_OPACITY);

        config.language = prefs.getString(LANGUAGE_PREF_STRING, DEFAULT_LANGUAGE);

        // Checkbox preferences
        config.disableWarnings = prefs.getBoolean(DISABLE_TOASTS_PREF_STRING, DEFAULT_DISABLE_TOASTS);
        config.enableSops = prefs.getBoolean(SOPS_PREF_STRING, DEFAULT_SOPS);
        config.stretchVideo = prefs.getBoolean(STRETCH_PREF_STRING, DEFAULT_STRETCH);
        config.playHostAudio = prefs.getBoolean(HOST_AUDIO_PREF_STRING, DEFAULT_HOST_AUDIO);
        config.smallIconMode = prefs.getBoolean(SMALL_ICONS_PREF_STRING, getDefaultSmallMode(context));
        config.hostGamepadMode = prefs.getString("host_gamepad_mode", "host");
        String microphoneBackend = prefs.getString("host_microphone_backend", "host");
        config.requestedMicrophoneBackend = "usbip".equals(microphoneBackend) || "wasapi".equals(microphoneBackend)
                ? microphoneBackend : null;
        config.multiController = prefs.getBoolean(MULTI_CONTROLLER_PREF_STRING, DEFAULT_MULTI_CONTROLLER);
        config.usbDriver = prefs.getBoolean(USB_DRIVER_PREF_SRING, DEFAULT_USB_DRIVER);
        config.onscreenController = prefs.getBoolean(ONSCREEN_CONTROLLER_PREF_STRING, ONSCREEN_CONTROLLER_DEFAULT);
        config.onlyL3R3 = prefs.getBoolean(ONLY_L3_R3_PREF_STRING, ONLY_L3_R3_DEFAULT);
        config.showGuideButton = prefs.getBoolean(SHOW_GUIDE_BUTTON_PREF_STRING, SHOW_GUIDE_BUTTON_DEFAULT);
        config.enableHdr = prefs.getBoolean(ENABLE_HDR_PREF_STRING, DEFAULT_ENABLE_HDR) && !isShieldAtvFirmwareWithBrokenHdr();
        config.enablePip = prefs.getBoolean(ENABLE_PIP_PREF_STRING, DEFAULT_ENABLE_PIP);
        config.enablePerfOverlay = HudPreferences.isEnabled(prefs);
        config.bindAllUsb = prefs.getBoolean(BIND_ALL_USB_STRING, DEFAULT_BIND_ALL_USB);
        config.mouseEmulation = prefs.getBoolean(MOUSE_EMULATION_STRING, DEFAULT_MOUSE_EMULATION);
        config.mouseNavButtons = prefs.getBoolean(MOUSE_NAV_BUTTONS_STRING, DEFAULT_MOUSE_NAV_BUTTONS);
        config.unlockFps = prefs.getBoolean(UNLOCK_FPS_STRING, DEFAULT_UNLOCK_FPS);
        config.vibrateOsc = prefs.getBoolean(VIBRATE_OSC_PREF_STRING, DEFAULT_VIBRATE_OSC);
        config.vibrateFallbackToDevice = prefs.getBoolean(VIBRATE_FALLBACK_PREF_STRING, DEFAULT_VIBRATE_FALLBACK);
        config.vibrateFallbackToDeviceStrength = prefs.getInt(VIBRATE_FALLBACK_STRENGTH_PREF_STRING, DEFAULT_VIBRATE_FALLBACK_STRENGTH);
        config.flipFaceButtons = prefs.getBoolean(FLIP_FACE_BUTTONS_PREF_STRING, DEFAULT_FLIP_FACE_BUTTONS);
        config.autoTextKeyboard = prefs.getBoolean("checkbox_auto_text_keyboard", true);
        config.oscRightStickMouseLook = prefs.getBoolean("checkbox_osc_right_stick_mouse_look", false);
        config.nativeMultiTouch = prefs.getBoolean("checkbox_native_multi_touch", false);
        config.reloadTouchPreferences(context);
        config.enableLatencyToast = prefs.getBoolean(LATENCY_TOAST_PREF_STRING, DEFAULT_LATENCY_TOAST);
        config.localCursor = prefs.getBoolean(LOCAL_CURSOR_PREF_STRING, DEFAULT_LOCAL_CURSOR);
        config.enableAudioFx = prefs.getBoolean(ENABLE_AUDIO_FX_PREF_STRING, DEFAULT_ENABLE_AUDIO_FX);
        config.reduceRefreshRate = prefs.getBoolean(REDUCE_REFRESH_RATE_PREF_STRING, DEFAULT_REDUCE_REFRESH_RATE);
        config.fullRange = prefs.getBoolean(FULL_RANGE_PREF_STRING, DEFAULT_FULL_RANGE);
        config.gamepadTouchpadAsMouse = prefs.getBoolean(GAMEPAD_TOUCHPAD_AS_MOUSE_PREF_STRING, DEFAULT_GAMEPAD_TOUCHPAD_AS_MOUSE);
        config.gamepadMotionSensors = prefs.getBoolean(GAMEPAD_MOTION_SENSORS_PREF_STRING, DEFAULT_GAMEPAD_MOTION_SENSORS);
        config.gamepadMotionSensorsFallbackToDevice = prefs.getBoolean(GAMEPAD_MOTION_FALLBACK_PREF_STRING, DEFAULT_GAMEPAD_MOTION_FALLBACK);
        config.keyboardInterceptor = prefs.getBoolean(KEYBOARD_INTERCEPTOR_PREF_STRING, DEFAULT_KEYBOARD_INTERCEPTOR);
        config.externalKeyboardEscPassThrough = prefs.getBoolean(
                EXTERNAL_KEYBOARD_ESC_PASSTHROUGH_PREF_STRING, DEFAULT_EXTERNAL_KEYBOARD_ESC_PASSTHROUGH);
        config.shortcutRailEnabled = prefs.getBoolean(
                SHORTCUT_RAIL_ENABLED_PREF_STRING, DEFAULT_SHORTCUT_RAIL_ENABLED);
        config.shortcutRailActions = prefs.getStringSet(
                SHORTCUT_RAIL_ACTIONS_PREF_STRING, ShortcutRailConfiguration.defaults());
        config.rendezvousServers = prefs.getString(
                RENDEZVOUS_SERVERS_PREF_STRING, com.limelight.computers.HostInvite.DEFAULT_RENDEZVOUS_SERVERS);

        return config;
    }

    public static PreferenceConfiguration readPreferences(Context context, String hostUuid) {
        PreferenceConfiguration config = readPreferences(context);
        if (context == null || hostUuid == null || hostUuid.trim().isEmpty()) {
            return config;
        }
        boolean hasHostRes = HostStreamPreferences.has(context, hostUuid, RESOLUTION_PREF_STRING);
        if (hasHostRes) {
            String resStr = HostStreamPreferences.getString(context, hostUuid, RESOLUTION_PREF_STRING, DEFAULT_RESOLUTION);
            if ("auto".equals(resStr) || "match_client".equals(resStr)) {
                applySmartDisplayResolution(context, config);
            } else {
                config.width = getWidthFromResolutionString(resStr);
                config.height = getHeightFromResolutionString(resStr);
            }
        }
        if (HostStreamPreferences.has(context, hostUuid, FPS_PREF_STRING)) {
            try {
                config.fps = Integer.parseInt(
                        HostStreamPreferences.getString(context, hostUuid, FPS_PREF_STRING, Integer.toString(config.fps)));
            } catch (NumberFormatException ignored) {
            }
        }
        if (HostStreamPreferences.has(context, hostUuid, SMART_DISPLAY_PREF_STRING)) {
            config.smartDisplay = HostStreamPreferences.getBoolean(
                    context, hostUuid, SMART_DISPLAY_PREF_STRING, config.smartDisplay);
            if (config.smartDisplay) {
                applySmartDisplayResolution(context, config);
            } else if (!hasHostRes) {
                SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
                String manualRes = prefs.getString(RESOLUTION_PREF_STRING, DEFAULT_RESOLUTION);
                config.width = getWidthFromResolutionString(manualRes);
                config.height = getHeightFromResolutionString(manualRes);
            }
        }
        if (HostStreamPreferences.has(context, hostUuid, BITRATE_PREF_STRING)) {
            int hostBitrate = HostStreamPreferences.getInt(context, hostUuid, BITRATE_PREF_STRING, config.bitrate);
            if (hostBitrate > 0) {
                config.bitrate = hostBitrate;
            }
        }
        if (HostStreamPreferences.has(context, hostUuid, AUTO_BITRATE_PREF_STRING)) {
            config.autoBitrate = HostStreamPreferences.getBoolean(
                    context, hostUuid, AUTO_BITRATE_PREF_STRING, config.autoBitrate);
        }
        if (HostStreamPreferences.has(context, hostUuid, AUTO_BITRATE_MODE_PREF_STRING)) {
            config.autoBitrateMode = HostStreamPreferences.getString(
                    context, hostUuid, AUTO_BITRATE_MODE_PREF_STRING, config.autoBitrateMode);
        }
        if (HostStreamPreferences.has(context, hostUuid, ENABLE_HDR_PREF_STRING)) {
            config.enableHdr = HostStreamPreferences.getBoolean(
                    context, hostUuid, ENABLE_HDR_PREF_STRING, config.enableHdr) && !isShieldAtvFirmwareWithBrokenHdr();
        }
        if (HostStreamPreferences.has(context, hostUuid, STRETCH_PREF_STRING)) {
            config.stretchVideo = HostStreamPreferences.getBoolean(
                    context, hostUuid, STRETCH_PREF_STRING, config.stretchVideo);
        }
        if (HostStreamPreferences.has(context, hostUuid, VIDEO_FORMAT_PREF_STRING)) {
            config.videoFormat = parseVideoFormat(
                    HostStreamPreferences.getString(context, hostUuid, VIDEO_FORMAT_PREF_STRING, DEFAULT_VIDEO_FORMAT));
        }
        if (HostStreamPreferences.has(context, hostUuid, TOUCHSCREEN_TRACKPAD_PREF_STRING)) {
            config.touchscreenTrackpad = HostStreamPreferences.getBoolean(
                    context, hostUuid, TOUCHSCREEN_TRACKPAD_PREF_STRING, config.touchscreenTrackpad);
        }
        if (HostStreamPreferences.has(context, hostUuid, TOUCHPAD_SPEED_PREF)) {
            String speed = HostStreamPreferences.getString(context, hostUuid, TOUCHPAD_SPEED_PREF, "100");
            String[] supportedSpeeds = context.getResources().getStringArray(R.array.touchpad_pointer_speed_values);
            if (java.util.Arrays.asList(supportedSpeeds).contains(speed)) {
                config.touchpadSpeedPercent = Integer.parseInt(speed);
            }
        }
        if (HostStreamPreferences.has(context, hostUuid, LOCAL_CURSOR_PREF_STRING)) {
            config.localCursor = HostStreamPreferences.getBoolean(
                    context, hostUuid, LOCAL_CURSOR_PREF_STRING, config.localCursor);
        }
        if (HostStreamPreferences.has(context, hostUuid, GYRO_MOUSE_PREF_STRING)) {
            config.enableGyroMouse = HostStreamPreferences.getBoolean(
                    context, hostUuid, GYRO_MOUSE_PREF_STRING, config.enableGyroMouse);
        }
        if (HostStreamPreferences.has(context, hostUuid, "checkbox_auto_text_keyboard")) {
            config.autoTextKeyboard = HostStreamPreferences.getBoolean(
                    context, hostUuid, "checkbox_auto_text_keyboard", config.autoTextKeyboard);
        }
        if (HostStreamPreferences.has(context, hostUuid, ONSCREEN_CONTROLLER_PREF_STRING)) {
            config.onscreenController = HostStreamPreferences.getBoolean(
                    context, hostUuid, ONSCREEN_CONTROLLER_PREF_STRING, config.onscreenController);
        }
        if (HostStreamPreferences.has(context, hostUuid, ENABLE_PIP_PREF_STRING)) {
            config.enablePip = HostStreamPreferences.getBoolean(
                    context, hostUuid, ENABLE_PIP_PREF_STRING, config.enablePip);
        }
        return config;
    }
}
