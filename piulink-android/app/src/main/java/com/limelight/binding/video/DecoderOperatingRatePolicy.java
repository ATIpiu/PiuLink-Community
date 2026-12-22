package com.limelight.binding.video;

import java.util.Locale;

/**
 * Policy for {@code MediaFormat.KEY_OPERATING_RATE} (Short.MAX_VALUE) gating and
 * per-session runtime failure downgrade.
 *
 * Restricts aggressive max operating rate to verified Qualcomm hardware decoders
 * (excluding Adreno 620 and software decoders), and latches it off for the remainder
 * of the session once any non-HDR runtime codec recovery occurs so stop/reset recovery
 * and full decoder rebuilds never re-apply the aggressive rate profile.
 */
final class DecoderOperatingRatePolicy {
    static final int MIN_SDK_FOR_OPERATING_RATE = 23; // Build.VERSION_CODES.M
    private static final String[] QUALCOMM_HARDWARE_PREFIXES = {
            "omx.qcom",
            "c2.qti"
    };

    private volatile boolean disabledForSession;

    static boolean decoderSupportsMaxOperatingRate(String decoderName, int sdkInt, boolean adreno620) {
        if (sdkInt < MIN_SDK_FOR_OPERATING_RATE || decoderName == null || adreno620) {
            return false;
        }
        String lower = decoderName.toLowerCase(Locale.ROOT);
        if (lower.contains("sw")) {
            return false;
        }
        for (String prefix : QUALCOMM_HARDWARE_PREFIXES) {
            if (lower.startsWith(prefix)) {
                return true;
            }
        }
        return false;
    }

    static boolean shouldApplyMaxOperatingRate(String decoderName, int sdkInt, boolean adreno620,
                                               boolean allowMaxOperatingRate) {
        return allowMaxOperatingRate && decoderSupportsMaxOperatingRate(decoderName, sdkInt, adreno620);
    }

    void reset() {
        disabledForSession = false;
    }

    boolean isAllowed() {
        return !disabledForSession;
    }

    /**
     * Called when runtime codec recovery executes.
     *
     * @param expectedHdrRestart {@code true} when recovery is an intentional HDR metadata restart.
     * @return {@code true} if this call newly disabled max operating rate for the session.
     */
    boolean onRuntimeRecovery(boolean expectedHdrRestart) {
        if (expectedHdrRestart || disabledForSession) {
            return false;
        }
        disabledForSession = true;
        return true;
    }
}
