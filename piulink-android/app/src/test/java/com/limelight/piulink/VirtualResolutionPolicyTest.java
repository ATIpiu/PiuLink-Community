package com.limelight.piulink;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;

import java.util.Arrays;
import java.util.Collections;
import java.util.List;

import org.junit.Test;

public class VirtualResolutionPolicyTest {
    @Test
    public void rememberedModeWins() {
        assertEquals(2, VirtualResolutionPolicy.preferredIndex(
                new String[] {"1366x768", "1920x1080", "3840x2160"}, "3840x2160"));
    }

    @Test
    public void recommendedModeDoesNotDependOnHostOrdering() {
        assertEquals(2, VirtualResolutionPolicy.preferredIndex(
                new String[] {"1366x768", "3840x2160", "2560x1440", "1920x1080"}, ""));
    }

    @Test
    public void removedRememberedModeFallsBackSafely() {
        assertEquals(1, VirtualResolutionPolicy.preferredIndex(
                new String[] {"1366x768", "1920x1080"}, "3840x2160"));
    }

    @Test
    public void managedVirtualWithEmptyModesPassesThroughSavedResolution() {
        DisplayInventoryClient.Mode mode = MonitorSelection.resolveConnectVirtualMode(
                "2560x1600", 90, 60, 120, Collections.emptyList(), false, true);
        assertNotNull(mode);
        assertEquals(2560, mode.width);
        assertEquals(1600, mode.height);
        assertEquals(90, mode.fps);
    }

    @Test
    public void managedVirtualMissingCustomResolutionPreservesSavedModeClampedToPanelFps() {
        List<DisplayInventoryClient.Mode> advertised = Arrays.asList(
                new DisplayInventoryClient.Mode(1920, 1080, 60),
                new DisplayInventoryClient.Mode(2560, 1440, 60));
        DisplayInventoryClient.Mode mode = MonitorSelection.resolveConnectVirtualMode(
                "2800x1752", 120, 60, 90, advertised, false, true);
        assertNotNull(mode);
        assertEquals(2800, mode.width);
        assertEquals(1752, mode.height);
        assertEquals(90, mode.fps);
    }

    @Test
    public void matchingAdvertisedModeUsesClosestRefreshRate() {
        List<DisplayInventoryClient.Mode> advertised = Arrays.asList(
                new DisplayInventoryClient.Mode(1920, 1080, 60),
                new DisplayInventoryClient.Mode(2560, 1600, 60),
                new DisplayInventoryClient.Mode(2560, 1600, 120));
        DisplayInventoryClient.Mode mode = MonitorSelection.resolveConnectVirtualMode(
                "2560x1600", 90, 60, 120, advertised, false, true);
        assertNotNull(mode);
        assertEquals(2560, mode.width);
        assertEquals(1600, mode.height);
        assertEquals(120, mode.fps);
    }

    @Test
    public void portraitPreferenceOverridesSavedDesktopResolutionWhenAdvertised() {
        List<DisplayInventoryClient.Mode> advertised = Arrays.asList(
                new DisplayInventoryClient.Mode(1920, 1080, 60),
                new DisplayInventoryClient.Mode(1440, 2160, 60),
                new DisplayInventoryClient.Mode(2560, 1600, 60));
        DisplayInventoryClient.Mode mode = MonitorSelection.resolveConnectVirtualMode(
                "2560x1600", 60, 60, 120, advertised, true, true);
        assertNotNull(mode);
        assertEquals(1440, mode.width);
        assertEquals(2160, mode.height);
        assertEquals(60, mode.fps);
    }

    @Test
    public void invalidSavedResolutionFallsBackToAdvertised1080p() {
        List<DisplayInventoryClient.Mode> advertised = Arrays.asList(
                new DisplayInventoryClient.Mode(1366, 768, 60),
                new DisplayInventoryClient.Mode(1920, 1080, 60));
        DisplayInventoryClient.Mode mode = MonitorSelection.resolveConnectVirtualMode(
                "1921x1080", 60, 60, 120, advertised, false, true);
        assertNotNull(mode);
        assertEquals(1920, mode.width);
        assertEquals(1080, mode.height);
        assertEquals(60, mode.fps);
        assertNull(MonitorSelection.parseVirtualResolutionMode("bad", 60, 60));
    }

    @Test
    public void managedVirtualDoesNotCapHighRefreshRateToLowerAdvertised60Hz() {
        List<DisplayInventoryClient.Mode> advertised = Arrays.asList(
                new DisplayInventoryClient.Mode(1920, 1080, 60),
                new DisplayInventoryClient.Mode(2400, 1080, 60));
        DisplayInventoryClient.Mode mode = MonitorSelection.resolveConnectVirtualMode(
                "2400x1080", 120, 60, 120, advertised, false, true);
        assertNotNull(mode);
        assertEquals(2400, mode.width);
        assertEquals(1080, mode.height);
        assertEquals(120, mode.fps);
    }

    @Test
    public void unmanagedVirtualStillUsesAdvertisedRefreshRate() {
        List<DisplayInventoryClient.Mode> advertised = Arrays.asList(
                new DisplayInventoryClient.Mode(1920, 1080, 60),
                new DisplayInventoryClient.Mode(2400, 1080, 60));
        DisplayInventoryClient.Mode mode = MonitorSelection.resolveConnectVirtualMode(
                "2400x1080", 120, 60, 120, advertised, false, false);
        assertNotNull(mode);
        assertEquals(2400, mode.width);
        assertEquals(1080, mode.height);
        assertEquals(60, mode.fps);
    }
}
