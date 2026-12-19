package com.limelight.preferences;

import org.junit.Test;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

public class PreferenceConfigurationTest {
    @Test
    public void orientationFollowsVideoDimensionsOnTabletButNotTv() {
        assertTrue(PreferenceConfiguration.usePortraitStream(1440, 2160, false));
        assertFalse(PreferenceConfiguration.usePortraitStream(2160, 1440, false));
        assertFalse(PreferenceConfiguration.usePortraitStream(1440, 2160, true));
        assertFalse(PreferenceConfiguration.usePortraitStream(1440, 1440, false));
        assertFalse(PreferenceConfiguration.usePortraitStream(0, 2160, false));
    }

    @Test
    public void smartDisplayUsesLandscapePhysicalResolution() {
        assertArrayEquals(
                new int[] { 3096, 2064 },
                PreferenceConfiguration.calculateSmartDisplayResolution(2064, 3096));
    }

    @Test
    public void smartDisplayRoundsCodecDimensionsDownToEvenPixels() {
        assertArrayEquals(
                new int[] { 2532, 1170 },
                PreferenceConfiguration.calculateSmartDisplayResolution(1171, 2533));
    }
}
