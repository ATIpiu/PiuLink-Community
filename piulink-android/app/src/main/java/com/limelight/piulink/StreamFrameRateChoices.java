package com.limelight.piulink;

import android.app.Activity;
import android.content.Context;
import android.preference.PreferenceManager;
import android.content.SharedPreferences;

import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.function.IntPredicate;

/**
 * Single source of frame-rate choices for both the in-stream display panel and the settings page.
 */
public final class StreamFrameRateChoices {
    private static final int[] FALLBACK_RATES = {24, 30, 45, 60, 90, 120, 144, 165, 180, 200, 240};
    private static final String CACHE_PREFIX = "piulink_stream_fps_choices:";
    private static final String LAST_STREAM_KEY = CACHE_PREFIX + "last";

    public interface Support {
        boolean supports(int width, int height, int fps);
    }

    private StreamFrameRateChoices() { }

    public static List<Integer> candidates(int width, int height, int currentFps) {
        List<Integer> result = new ArrayList<>();
        if (width <= 0 || height <= 0 || currentFps <= 0) {
            return result;
        }
        int[] modes = null;
        try {
            modes = MoonBridge.rustStreamModeChoices(width, height, currentFps, true);
        } catch (RuntimeException | UnsatisfiedLinkError ignored) {
        }
        if (modes != null && modes.length >= 3) {
            for (int offset = 2; offset < modes.length; offset += 3) {
                addUnique(result, modes[offset]);
            }
        } else {
            for (int fps : FALLBACK_RATES) {
                addUnique(result, fps);
            }
            addUnique(result, currentFps);
            Collections.sort(result);
        }
        return result;
    }

    public static List<Integer> supported(int width, int height, int currentFps, Support support) {
        List<Integer> result = new ArrayList<>();
        for (int fps : candidates(width, height, currentFps)) {
            if (fps == currentFps || (support != null && support.supports(width, height, fps))) {
                result.add(fps);
            }
        }
        return result;
    }

    /**
     * Choices for the live in-stream picker. It uses the exact same filtering and fallback rules
     * as the settings page, and publishes the confirmed list so both UIs stay in sync.
     */
    public static List<Integer> forStream(Activity activity, int width, int height, int currentFps,
                                          Support support) {
        List<Integer> result = supported(width, height, currentFps, support);
        if (result.size() <= 1) {
            // Match forSettings(): do not collapse the picker to the current rate only when
            // codec capability probing is unavailable or reports a single candidate.
            result = candidates(width, height, currentFps);
            if (!result.contains(currentFps)) {
                result.add(currentFps);
                Collections.sort(result);
            }
        }
        rememberStreamChoices(activity, width, height, result);
        return result;
    }

    public static List<Integer> forSettings(Activity activity, PreferenceConfiguration prefs) {
        if (activity == null || prefs == null || prefs.width <= 0 || prefs.height <= 0) {
            return new ArrayList<>();
        }
        int currentFps = prefs.fps > 0 ? prefs.fps : 60;
        if (prefs.smartDisplay) {
            // Smart mode resolves to the Host display's actual size at connect time, which is not
            // known when the settings page renders. Check the last stream's confirmed list BEFORE
            // any stale manual-resolution cache so Smart mode stays aligned with the in-stream panel.
            List<Integer> lastStream = lastStreamRates(activity);
            if (!lastStream.isEmpty()) {
                ensureCurrentRate(lastStream, currentFps);
                return lastStream;
            }
        }
        // Prefer the exact list produced by the most recent stream at this size and codec mode.
        List<Integer> cached = cachedRates(activity, prefs);
        if (!cached.isEmpty()) {
            ensureCurrentRate(cached, currentFps);
            return cached;
        }
        IntPredicate decoderSupport = MediaCodecDecoderRenderer.settingsLiveFrameRateSupport(
                activity, prefs, prefs.width, prefs.height);
        List<Integer> result = supported(prefs.width, prefs.height, currentFps,
                (width, height, fps) -> decoderSupport.test(fps));
        if (result.size() <= 1) {
            // Capability probing can fail on devices with unusual codec metadata. Keep the
            // candidate list usable instead of reducing the row to the current value only.
            result = candidates(prefs.width, prefs.height, currentFps);
            ensureCurrentRate(result, currentFps);
        }
        return result;
    }

    public static void rememberStreamChoices(Context context, int width, int height, List<Integer> rates) {
        if (context == null || width <= 0 || height <= 0 || rates == null || rates.isEmpty()) {
            return;
        }
        StringBuilder serialized = new StringBuilder();
        for (int fps : rates) {
            if (fps <= 0) continue;
            if (serialized.length() > 0) serialized.append(',');
            serialized.append(fps);
        }
        if (serialized.length() == 0) return;
        String store = serialized.toString();
        String format = videoFormat(context);
        PreferenceManager.getDefaultSharedPreferences(context).edit()
                .putString(cacheKey(format, width, height), store)
                .putString(LAST_STREAM_KEY, format + "|" + width + "|" + height + "|" + store)
                .apply();
    }

    private static List<Integer> cachedRates(Context context, PreferenceConfiguration prefs) {
        SharedPreferences prefsStore = PreferenceManager.getDefaultSharedPreferences(context);
        return parseRates(prefsStore.getString(cacheKey(context, prefs.width, prefs.height), ""));
    }

    private static List<Integer> lastStreamRates(Context context) {
        SharedPreferences prefsStore = PreferenceManager.getDefaultSharedPreferences(context);
        String raw = prefsStore.getString(LAST_STREAM_KEY, "");
        if (raw == null || raw.isEmpty()) return new ArrayList<>();
        String[] parts = raw.split("\\|", -1);
        if (parts.length < 4 || !videoFormat(context).equals(parts[0])) return new ArrayList<>();
        try {
            if (Integer.parseInt(parts[1]) <= 0 || Integer.parseInt(parts[2]) <= 0) {
                return new ArrayList<>();
            }
        } catch (NumberFormatException ignored) {
            return new ArrayList<>();
        }
        return parseRates(parts[3]);
    }

    private static List<Integer> parseRates(String raw) {
        List<Integer> result = new ArrayList<>();
        if (raw == null || raw.isEmpty()) return result;
        try {
            for (String part : raw.split(",")) {
                int fps = Integer.parseInt(part.trim());
                if (fps > 0 && !result.contains(fps)) result.add(fps);
            }
        } catch (NumberFormatException ignored) {
            result.clear();
        }
        return result;
    }

    private static void ensureCurrentRate(List<Integer> rates, int currentFps) {
        if (!rates.contains(currentFps)) {
            rates.add(currentFps);
            Collections.sort(rates);
        }
    }

    private static String videoFormat(Context context) {
        return PreferenceManager.getDefaultSharedPreferences(context)
                .getString("video_format", "auto");
    }

    private static String cacheKey(String format, int width, int height) {
        return CACHE_PREFIX + format + ":" + width + "x" + height;
    }

    private static String cacheKey(Context context, int width, int height) {
        return cacheKey(videoFormat(context), width, height);
    }

    private static void addUnique(List<Integer> values, int fps) {
        if (fps > 0 && !values.contains(fps)) {
            values.add(fps);
        }
    }
}