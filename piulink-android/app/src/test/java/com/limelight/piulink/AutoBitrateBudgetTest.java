package com.limelight.piulink;

import org.junit.Test;

import static org.junit.Assert.assertEquals;

public class AutoBitrateBudgetTest {
    @Test
    public void vpnInviteKeepsInitialRateBelowBandwidthCeiling() {
        long packed = (30_000L << 32) | 4_000L;
        assertEquals(4_000, AutoBitrateManager.unpackSelectedKbps(packed));
        assertEquals(30_000, AutoBitrateManager.unpackCeilingKbps(packed));
    }

    @Test
    public void regularSessionUsesSameInitialRateAndCeiling() {
        long packed = (12_500L << 32) | 12_500L;
        assertEquals(12_500, AutoBitrateManager.unpackSelectedKbps(packed));
        assertEquals(12_500, AutoBitrateManager.unpackCeilingKbps(packed));
    }
}
