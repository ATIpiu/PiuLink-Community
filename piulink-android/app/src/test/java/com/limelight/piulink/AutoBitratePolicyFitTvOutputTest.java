package com.limelight.piulink;

import org.junit.Test;

import java.util.Arrays;
import java.util.Collections;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

public class AutoBitratePolicyFitTvOutputTest {

    private static void assertMode(int expectedWidth, int expectedHeight, int expectedFps,
                                   DisplayInventoryClient.Mode actual) {
        assertEquals(expectedWidth, actual.width);
        assertEquals(expectedHeight, actual.height);
        assertEquals(expectedFps, actual.fps);
    }

    @Test
    public void standard1080pAnd4kModes() {
        DisplayInventoryClient.Mode fullHd60 = new DisplayInventoryClient.Mode(1920, 1080, 60);
        DisplayInventoryClient.Mode uhd30 = new DisplayInventoryClient.Mode(3840, 2160, 30);
        DisplayInventoryClient.Mode uhd60 = new DisplayInventoryClient.Mode(3840, 2160, 60);
        DisplayInventoryClient.Mode hd60 = new DisplayInventoryClient.Mode(1280, 720, 60);

        assertMode(1920, 1080, 60, AutoBitratePolicy.fitTvOutput(uhd60, Arrays.asList(uhd30, fullHd60)));
        assertMode(3840, 2160, 60, AutoBitratePolicy.fitTvOutput(uhd60, Arrays.asList(fullHd60, uhd60)));
        assertMode(1920, 1080, 60, AutoBitratePolicy.fitTvOutput(uhd60, Arrays.asList(hd60, fullHd60)));

        DisplayInventoryClient.Mode remote720p30 = new DisplayInventoryClient.Mode(1280, 720, 30);
        assertMode(1280, 720, 30, AutoBitratePolicy.fitTvOutput(remote720p30, Collections.singletonList(fullHd60)));

        DisplayInventoryClient.Mode fullHd120 = new DisplayInventoryClient.Mode(1920, 1080, 120);
        assertMode(1920, 1080, 60, AutoBitratePolicy.fitTvOutput(fullHd120, Collections.singletonList(fullHd60)));
    }

    @Test
    public void ultraTallUltraWideAndOddDimensions() {
        DisplayInventoryClient.Mode fullHd60 = new DisplayInventoryClient.Mode(1920, 1080, 60);
        DisplayInventoryClient.Mode hd60 = new DisplayInventoryClient.Mode(1280, 720, 60);

        DisplayInventoryClient.Mode portrait = new DisplayInventoryClient.Mode(1080, 1920, 60);
        assertMode(606, 1080, 60, AutoBitratePolicy.fitTvOutput(portrait, Collections.singletonList(fullHd60)));

        DisplayInventoryClient.Mode superUltrawide = new DisplayInventoryClient.Mode(5120, 1440, 60);
        assertMode(1920, 540, 60, AutoBitratePolicy.fitTvOutput(superUltrawide, Collections.singletonList(fullHd60)));

        DisplayInventoryClient.Mode ultrawide = new DisplayInventoryClient.Mode(3440, 1440, 60);
        assertMode(1920, 802, 60, AutoBitratePolicy.fitTvOutput(ultrawide, Collections.singletonList(fullHd60)));

        DisplayInventoryClient.Mode oddStream = new DisplayInventoryClient.Mode(1921, 1081, 60);
        DisplayInventoryClient.Mode fittedOdd = AutoBitratePolicy.fitTvOutput(oddStream, Collections.singletonList(hd60));
        assertEquals(0, fittedOdd.width % 2);
        assertEquals(0, fittedOdd.height % 2);
        assertTrue(fittedOdd.width <= 1280 && fittedOdd.height <= 720);
        assertEquals(60, fittedOdd.fps);

        DisplayInventoryClient.Mode extremeWide = new DisplayInventoryClient.Mode(10000, 4, 60);
        DisplayInventoryClient.Mode smallTv = new DisplayInventoryClient.Mode(100, 100, 60);
        assertMode(100, 2, 60, AutoBitratePolicy.fitTvOutput(extremeWide, Collections.singletonList(smallTv)));
    }

    @Test
    public void boundaryAndInvalidInputs() {
        DisplayInventoryClient.Mode uhd60 = new DisplayInventoryClient.Mode(3840, 2160, 60);
        DisplayInventoryClient.Mode fullHd60 = new DisplayInventoryClient.Mode(1920, 1080, 60);

        assertMode(3840, 2160, 60, AutoBitratePolicy.fitTvOutput(uhd60, Collections.emptyList()));

        assertMode(3840, 2160, 60, AutoBitratePolicy.fitTvOutput(uhd60, Arrays.asList(
                new DisplayInventoryClient.Mode(0, 1080, 60),
                new DisplayInventoryClient.Mode(1920, 0, 60),
                new DisplayInventoryClient.Mode(1920, 1080, 0),
                new DisplayInventoryClient.Mode(-1920, 1080, 60)
        )));

        assertMode(1920, 1080, 60, AutoBitratePolicy.fitTvOutput(uhd60, Arrays.asList(
                new DisplayInventoryClient.Mode(0, 0, 120),
                fullHd60,
                new DisplayInventoryClient.Mode(3840, 2160, 0)
        )));

        DisplayInventoryClient.Mode zeroWidth = new DisplayInventoryClient.Mode(0, 1080, 60);
        assertMode(0, 1080, 60, AutoBitratePolicy.fitTvOutput(zeroWidth, Collections.singletonList(fullHd60)));

        DisplayInventoryClient.Mode zeroFps = new DisplayInventoryClient.Mode(3840, 2160, 0);
        assertMode(3840, 2160, 0, AutoBitratePolicy.fitTvOutput(zeroFps, Collections.singletonList(fullHd60)));
    }
}
