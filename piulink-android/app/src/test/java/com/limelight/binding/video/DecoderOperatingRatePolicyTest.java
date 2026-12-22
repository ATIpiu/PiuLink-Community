package com.limelight.binding.video;

import org.junit.Test;

import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

public class DecoderOperatingRatePolicyTest {

    @Test
    public void restrictsMaxOperatingRateToVerifiedQualcommHardwareDecoders() {
        // Non-Qualcomm hardware decoders (including XRing O3 tablet, MediaTek, Exynos)
        // and software decoders must NOT receive KEY_OPERATING_RATE=Short.MAX_VALUE.
        assertFalse(DecoderOperatingRatePolicy.decoderSupportsMaxOperatingRate("c2.xring.avc.decoder", 36, false));
        assertFalse(DecoderOperatingRatePolicy.decoderSupportsMaxOperatingRate("c2.xring.hevc.decoder", 36, false));
        assertFalse(DecoderOperatingRatePolicy.decoderSupportsMaxOperatingRate("c2.xring.av1.decoder", 36, false));
        assertFalse(DecoderOperatingRatePolicy.decoderSupportsMaxOperatingRate("c2.mtk.hevc.decoder", 34, false));
        assertFalse(DecoderOperatingRatePolicy.decoderSupportsMaxOperatingRate("c2.exynos.hevc.decoder", 34, false));
        assertFalse(DecoderOperatingRatePolicy.decoderSupportsMaxOperatingRate("c2.android.hevc.decoder", 34, false));
        assertFalse(DecoderOperatingRatePolicy.decoderSupportsMaxOperatingRate("OMX.google.h264.decoder", 34, false));
        assertFalse(DecoderOperatingRatePolicy.decoderSupportsMaxOperatingRate("OMX.qcom.video.decoder.hevcswvdec", 34, false));

        // Verified Qualcomm hardware decoders are eligible on API 23+ when not Adreno 620.
        assertTrue(DecoderOperatingRatePolicy.decoderSupportsMaxOperatingRate("c2.qti.hevc.decoder", 34, false));
        assertTrue(DecoderOperatingRatePolicy.decoderSupportsMaxOperatingRate("OMX.qcom.video.decoder.avc", 30, false));

        // Adreno 620 and pre-Marshmallow remain excluded.
        assertFalse(DecoderOperatingRatePolicy.decoderSupportsMaxOperatingRate("c2.qti.hevc.decoder", 34, true));
        assertFalse(DecoderOperatingRatePolicy.decoderSupportsMaxOperatingRate("OMX.qcom.video.decoder.avc", 22, false));
    }

    @Test
    public void latchesMaxOperatingRateOffAfterRuntimeRecovery() {
        DecoderOperatingRatePolicy policy = new DecoderOperatingRatePolicy();
        assertTrue(policy.isAllowed());

        // Expected HDR metadata restart should not disable max operating rate.
        assertFalse(policy.onRuntimeRecovery(true));
        assertTrue(policy.isAllowed());

        // Runtime codec error / stall recovery disables max operating rate for the rest of the session.
        assertTrue(policy.onRuntimeRecovery(false));
        assertFalse(policy.isAllowed());
        assertFalse(
                "Session must remember runtime failure across subsequent rebuilds",
                DecoderOperatingRatePolicy.shouldApplyMaxOperatingRate("c2.qti.hevc.decoder", 34, false, policy.isAllowed())
        );

        // Subsequent recoveries remain latched off until a new session reset().
        assertFalse(policy.onRuntimeRecovery(false));
        assertFalse(policy.isAllowed());

        policy.reset();
        assertTrue(policy.isAllowed());
    }
}
