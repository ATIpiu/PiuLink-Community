package com.limelight.piulink;

import org.junit.Test;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

public class AutoBitratePolicyTest {
    @Test public void physicalInviteUsesItsOwnBudgetWhileVpnIsActive() {
        assertFalse(AutoBitrateManager.usesVpnTransport(true, true));
        assertTrue(AutoBitrateManager.usesVpnTransport(true, false));
        assertFalse(AutoBitrateManager.usesVpnTransport(false, false));
    }

    @Test public void tvKeepsFrameRateWithinSupportedOutputModes() {
        DisplayInventoryClient.Mode fullHd = new DisplayInventoryClient.Mode(1920, 1080, 60);
        DisplayInventoryClient.Mode source = new DisplayInventoryClient.Mode(3840, 2160, 60);
        DisplayInventoryClient.Mode fitted = AutoBitratePolicy.fitTvOutput(source, java.util.Arrays.asList(
                new DisplayInventoryClient.Mode(3840, 2160, 30), fullHd));
        assertEquals(1920, fitted.width);
        assertEquals(1080, fitted.height);
        assertEquals(60, fitted.fps);
        assertEquals(source, AutoBitratePolicy.fitTvOutput(source, java.util.Arrays.asList(fullHd, source)));
    }

    @Test public void tvPreservesPortraitAspectAndRemoteCaps() {
        DisplayInventoryClient.Mode fullHd = new DisplayInventoryClient.Mode(1920, 1080, 60);
        DisplayInventoryClient.Mode portrait = new DisplayInventoryClient.Mode(1080, 1920, 60);
        DisplayInventoryClient.Mode fitted = AutoBitratePolicy.fitTvOutput(portrait, java.util.Collections.singletonList(fullHd));
        assertEquals(606, fitted.width);
        assertEquals(1080, fitted.height);
        DisplayInventoryClient.Mode remote = new DisplayInventoryClient.Mode(1280, 720, 30);
        assertEquals(remote, AutoBitratePolicy.fitTvOutput(remote, java.util.Collections.singletonList(fullHd)));
    }

    @Test public void remotePhysicalModeFitsTheSourceInEitherOrientation() {
        assertMode(1920, 1080, 30, "private", 3840, 2160, true, "balanced", false);
        assertMode(1080, 1728, 30, "remote", 1600, 2560, true, "balanced", false);
        assertMode(2560, 1080, 60, "private", 5120, 2160, true, "quality", false);
        assertMode(1280, 720, 30, "metered", 3840, 2160, true, "quality", true);
        assertMode(800, 600, 30, "private", 800, 600, true, "stable", false);
        assertMode(3840, 2160, 60, "local", 3840, 2160, true, "balanced", false);
        assertMode(3840, 2160, 60, "private", 3840, 2160, false, "balanced", false);
        assertMode(2560, 1080, 120, "private", 5120, 2160, 120, true, "quality", false);
        assertMode(3840, 2160, 30, "local", 3840, 2160, 30, true, "balanced", false);
        assertMode(3840, 2160, 30, "private", 3840, 2160, 30, false, "balanced", false);
        assertMode(3840, 2160, 120, "local", 3840, 2160, 120, true, "balanced", false);
        assertMode(3840, 2160, 120, "private", 3840, 2160, 120, false, "balanced", false);
    }

    private static void assertMode(int width, int height, int fps, String route, int sourceWidth,
                                   int sourceHeight, boolean auto, String mode, boolean save) {
        DisplayInventoryClient.Mode result = AutoBitratePolicy.physicalMode(route, sourceWidth, sourceHeight, auto, mode, save);
        assertEquals(width, result.width);
        assertEquals(height, result.height);
        assertEquals(fps, result.fps);
    }

    private static void assertMode(int width, int height, int fps, String route, int sourceWidth,
                                   int sourceHeight, int configuredFps, boolean auto, String mode, boolean save) {
        DisplayInventoryClient.Mode result = AutoBitratePolicy.physicalMode(route, sourceWidth, sourceHeight, configuredFps, auto, mode, save);
        assertEquals(width, result.width);
        assertEquals(height, result.height);
        assertEquals(fps, result.fps);
    }

    @Test public void localTargetWinsEvenWhenTailscaleVpnIsActive() {
        assertEquals("local", AutoBitrateManager.classifyRoute(
                "192.168.1.8", true, false, true));
        assertEquals("private", AutoBitrateManager.classifyRoute(
                "100.70.102.126", true, false, true));
    }

    @Test public void privateAddressReachedThroughVpnUsesOverlayBudget() {
        String route = AutoBitrateManager.classifyRoute("192.168.8.2", true, false, false);
        assertEquals("private", route);
    }

    @Test public void localLanFeedbackFlagEnabledOnlyForConfirmedLocalRoute() {
        assertTrue(AutoBitrateManager.isLocalLanRoute("local", false));
        assertFalse(AutoBitrateManager.isLocalLanRoute("local", true));
        assertFalse(AutoBitrateManager.isLocalLanRoute("remote", false));
        assertFalse(AutoBitrateManager.isLocalLanRoute("private", false));
        assertFalse(AutoBitrateManager.isLocalLanRoute("private", true));
        assertFalse(AutoBitrateManager.isLocalLanRoute("metered", false));
    }

    @Test public void congestionGuardToleratesBriefLossButCutsSustainedSevereLossWhenHoldQualityEnabled() {
        AutoBitrateManager.CongestionGuard guard =
                new AutoBitrateManager.CongestionGuard(true, true, false, 24_000);
        // Single brief mild loss window still holds quality.
        assertEquals(0, guard.reconcile(0, 24_000, 18_000, 4, 60, 25, 1_000));
        // Clean window resets sustained loss counters.
        assertEquals(0, guard.reconcile(0, 24_000, 22_000, 0, 60, 25, 2_000));
        // Two consecutive severe loss windows (>=15%) cut bitrate even with holdQuality enabled.
        assertEquals(0, guard.reconcile(0, 24_000, 12_000, 12, 60, 40, 3_000));
        assertEquals(15_600, guard.reconcile(0, 24_000, 10_000, 15, 60, 45, 4_000));
        // Respects 4-second cooldown after reduction.
        assertEquals(0, guard.reconcile(0, 15_600, 8_000, 15, 60, 45, 5_000));
        assertEquals(0, guard.reconcile(0, 15_600, 8_000, 15, 60, 45, 7_000));
    }

    @Test public void congestionGuardCutsNonVpnBufferbloatAndBlocksRampUpDuringElevatedRtt() {
        AutoBitrateManager.CongestionGuard guard =
                new AutoBitrateManager.CongestionGuard(true, true, false, 24_000);
        // Establish 20 ms baseline RTT.
        assertEquals(0, guard.reconcile(0, 20_000, 18_000, 0, 60, 20, 1_000));
        assertEquals(0, guard.reconcile(0, 20_000, 18_000, 0, 60, 20, 2_000));
        assertEquals(0, guard.reconcile(0, 20_000, 18_000, 0, 60, 20, 3_000));
        // Elevated RTT suppresses native ramp-up proposals.
        assertEquals(0, guard.reconcile(23_000, 20_000, 18_000, 0, 60, 95, 4_000));
        assertEquals(0, guard.reconcile(0, 20_000, 18_000, 0, 60, 110, 5_000));
        // Third consecutive elevated RTT window triggers 20% backoff.
        assertEquals(16_000, guard.reconcile(0, 20_000, 18_000, 0, 60, 120, 6_000));
        // Does not repeatedly cut while delayReductionApplied remains set.
        assertEquals(0, guard.reconcile(0, 16_000, 15_000, 0, 60, 120, 11_000));
        assertEquals(0, guard.reconcile(0, 16_000, 15_000, 0, 60, 120, 12_000));
        assertEquals(0, guard.reconcile(0, 16_000, 15_000, 0, 60, 120, 13_000));
    }

}
