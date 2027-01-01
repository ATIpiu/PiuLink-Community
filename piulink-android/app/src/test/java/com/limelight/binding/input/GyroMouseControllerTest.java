package com.limelight.binding.input;

import android.view.Surface;

import org.junit.Test;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

public class GyroMouseControllerTest {
    private static final long STEP_10MS_NS = 10_000_000L; // 0.01s

    @Test
    public void firstSampleInitializesTimestampWithoutEmittingDelta() {
        GyroMouseController ctrl = new GyroMouseController((GyroMouseController.MouseMoveListener) null);
        short[] out = new short[2];
        assertFalse(ctrl.processGyroSample(1.0f, -1.0f, 0f, 1_000_000_000L, Surface.ROTATION_0, out));
        assertEquals(0, out[0]);
        assertEquals(0, out[1]);
    }

    @Test
    public void rotation0MapsYawToHorizontalAndPitchToVertical() {
        GyroMouseController ctrl = new GyroMouseController((GyroMouseController.MouseMoveListener) null);
        ctrl.setDeadzone(0.0f);
        ctrl.setSensitivity(1.0f);
        short[] out = new short[2];

        // Prime timestamp
        ctrl.processGyroSample(0f, 0f, 0f, 100_000_000L, Surface.ROTATION_0, out);

        // Turn right in portrait: wy = -1.0 rad/s -> dx = +6 px (1.0 * 0.01 * 600 * 1.0)
        // Tilt up in portrait: wx = +0.5 rad/s -> dy = -3 px
        assertTrue(ctrl.processGyroSample(0.5f, -1.0f, 0f, 100_000_000L + STEP_10MS_NS, Surface.ROTATION_0, out));
        assertEquals(6, out[0]);
        assertEquals(-3, out[1]);
    }

    @Test
    public void rotation90MapsLandscapeAxesCorrectly() {
        GyroMouseController ctrl = new GyroMouseController((GyroMouseController.MouseMoveListener) null);
        ctrl.setDeadzone(0.0f);
        ctrl.setSensitivity(1.0f);
        short[] out = new short[2];

        ctrl.processGyroSample(0f, 0f, 0f, 100_000_000L, Surface.ROTATION_90, out);

        // In ROTATION_90 (top of phone on left):
        // Turn right: wx = -1.0 rad/s -> dx = +6 px
        // Tilt up: wy = -0.5 rad/s -> dy = -3 px
        assertTrue(ctrl.processGyroSample(-1.0f, -0.5f, 0f, 100_000_000L + STEP_10MS_NS, Surface.ROTATION_90, out));
        assertEquals(6, out[0]);
        assertEquals(-3, out[1]);
    }

    @Test
    public void rotation180MapsUpsideDownPortraitAxesCorrectly() {
        GyroMouseController ctrl = new GyroMouseController((GyroMouseController.MouseMoveListener) null);
        ctrl.setDeadzone(0.0f);
        ctrl.setSensitivity(1.0f);
        short[] out = new short[2];

        ctrl.processGyroSample(0f, 0f, 0f, 100_000_000L, Surface.ROTATION_180, out);

        // In ROTATION_180:
        // Turn right: wy = +1.0 rad/s -> dx = +6 px
        // Tilt up: wx = -0.5 rad/s -> dy = -3 px
        assertTrue(ctrl.processGyroSample(-0.5f, 1.0f, 0f, 100_000_000L + STEP_10MS_NS, Surface.ROTATION_180, out));
        assertEquals(6, out[0]);
        assertEquals(-3, out[1]);
    }

    @Test
    public void rotation270MapsReverseLandscapeAxesCorrectly() {
        GyroMouseController ctrl = new GyroMouseController((GyroMouseController.MouseMoveListener) null);
        ctrl.setDeadzone(0.0f);
        ctrl.setSensitivity(1.0f);
        short[] out = new short[2];

        ctrl.processGyroSample(0f, 0f, 0f, 100_000_000L, Surface.ROTATION_270, out);

        // In ROTATION_270 (top of phone on right):
        // Turn right: wx = +1.0 rad/s -> dx = +6 px
        // Tilt up: wy = +0.5 rad/s -> dy = -3 px
        assertTrue(ctrl.processGyroSample(1.0f, 0.5f, 0f, 100_000_000L + STEP_10MS_NS, Surface.ROTATION_270, out));
        assertEquals(6, out[0]);
        assertEquals(-3, out[1]);
    }

    @Test
    public void deadzoneSuppressesMicroJitterAndSmoothsThreshold() {
        GyroMouseController ctrl = new GyroMouseController((GyroMouseController.MouseMoveListener) null);
        ctrl.setSensitivity(1.0f);
        ctrl.setDeadzone(0.03f);
        short[] out = new short[2];

        ctrl.processGyroSample(0f, 0f, 0f, 100_000_000L, Surface.ROTATION_0, out);

        // Micro-jitter at 0.025 rad/s (< 0.03 deadzone) should produce no movement even over many ticks
        long t = 100_000_000L;
        for (int i = 0; i < 20; i++) {
            t += STEP_10MS_NS;
            assertFalse(ctrl.processGyroSample(0.025f, -0.029f, 0f, t, Surface.ROTATION_0, out));
        }

        // Above deadzone: rate = 1.03 rad/s -> effective rate = 1.00 rad/s -> 6 px
        t += STEP_10MS_NS;
        assertTrue(ctrl.processGyroSample(0f, -1.03f, 0f, t, Surface.ROTATION_0, out));
        assertEquals(6, out[0]);
        assertEquals(0, out[1]);
    }

    @Test
    public void sensitivityAndInversionFlagsScaleAndFlipDeltas() {
        GyroMouseController ctrl = new GyroMouseController((GyroMouseController.MouseMoveListener) null);
        ctrl.setDeadzone(0.0f);
        ctrl.setSensitivity(2.5f);
        ctrl.setInvertX(true);
        ctrl.setInvertY(true);
        short[] out = new short[2];

        ctrl.processGyroSample(0f, 0f, 0f, 100_000_000L, Surface.ROTATION_0, out);

        // Base 1.0 * 0.01 * 600 * 2.5 = 15 px; inverted -> dx = -15, dy = +15
        assertTrue(ctrl.processGyroSample(1.0f, -1.0f, 0f, 100_000_000L + STEP_10MS_NS, Surface.ROTATION_0, out));
        assertEquals(-15, out[0]);
        assertEquals(15, out[1]);

        // Clamping checks
        ctrl.setSensitivity(0.05f);
        assertEquals(GyroMouseController.MIN_SENSITIVITY, ctrl.getSensitivity(), 1e-6f);
        ctrl.setSensitivity(99.0f);
        assertEquals(GyroMouseController.MAX_SENSITIVITY, ctrl.getSensitivity(), 1e-6f);
        ctrl.setSensitivity(Float.NaN);
        assertEquals(GyroMouseController.DEFAULT_SENSITIVITY, ctrl.getSensitivity(), 1e-6f);
    }

    @Test
    public void subPixelAccumulatorPreservesFractionalMovement() {
        GyroMouseController ctrl = new GyroMouseController((GyroMouseController.MouseMoveListener) null);
        ctrl.setDeadzone(0.0f);
        ctrl.setSensitivity(1.0f);
        short[] out = new short[2];

        long t = 100_000_000L;
        ctrl.processGyroSample(0f, 0f, 0f, t, Surface.ROTATION_0, out);

        // 0.05 rad/s * 0.01s * 600 = 0.3 px per sample
        // Sample 1: 0.3 -> 0
        // Sample 2: 0.6 -> 0
        // Sample 3: 0.9 -> 0
        // Sample 4: 1.2 -> emits 1, remainder 0.2
        int totalX = 0;
        for (int i = 0; i < 10; i++) {
            t += STEP_10MS_NS;
            if (ctrl.processGyroSample(0f, -0.05f, 0f, t, Surface.ROTATION_0, out)) {
                totalX += out[0];
            }
        }
        // 10 * 0.3 = 3.0 px total
        assertEquals(3, totalX);
    }

    @Test
    public void timestampDeltaIsClampedAndNonPositiveIgnored() {
        GyroMouseController ctrl = new GyroMouseController((GyroMouseController.MouseMoveListener) null);
        ctrl.setDeadzone(0.0f);
        ctrl.setSensitivity(1.0f);
        short[] out = new short[2];

        long t = 1_000_000_000L;
        ctrl.processGyroSample(0f, 0f, 0f, t, Surface.ROTATION_0, out);

        // Duplicate timestamp ignored
        assertFalse(ctrl.processGyroSample(0f, -1.0f, 0f, t, Surface.ROTATION_0, out));

        // Huge 5-second pause clamped to MAX_DT_SECONDS (0.05s): 1.0 * 0.05 * 600 = 30 px
        t += 5_000_000_000L;
        assertTrue(ctrl.processGyroSample(0f, -1.0f, 0f, t, Surface.ROTATION_0, out));
        assertEquals(30, out[0]);

        // Tiny 100us interval clamped to MIN_DT_SECONDS (0.001s): 2.0 * 0.001 * 600 = 1.2 -> 1 px
        t += 100_000L;
        assertTrue(ctrl.processGyroSample(0f, -2.0f, 0f, t, Surface.ROTATION_0, out));
        assertEquals(1, out[0]);
    }

    @Test
    public void extremeAngularVelocityClampsToShortRangeAndResetClearsState() {
        assertEquals(Short.MAX_VALUE, GyroMouseController.clampToShort(100_000));
        assertEquals(Short.MIN_VALUE, GyroMouseController.clampToShort(-100_000));

        GyroMouseController ctrl = new GyroMouseController((GyroMouseController.MouseMoveListener) null);
        ctrl.setDeadzone(0.0f);
        ctrl.setSensitivity(1.0f);
        short[] out = new short[2];

        ctrl.processGyroSample(0f, 0f, 0f, 100_000_000L, Surface.ROTATION_0, out);
        // Accumulate 0.6 px
        ctrl.processGyroSample(0f, -0.1f, 0f, 100_000_000L + STEP_10MS_NS, Surface.ROTATION_0, out);
        ctrl.reset();
        // After reset, next sample must re-initialize timestamp without emitting anything
        assertFalse(ctrl.processGyroSample(0f, -0.1f, 0f, 200_000_000L, Surface.ROTATION_0, out));
    }

    @Test
    public void nonFiniteAngularVelocitySamplesAreIgnoredWithoutPoisoningState() {
        GyroMouseController ctrl = new GyroMouseController((GyroMouseController.MouseMoveListener) null);
        ctrl.setDeadzone(0.0f);
        ctrl.setSensitivity(1.0f);
        short[] out = new short[2];

        long t = 1_000_000_000L;
        ctrl.processGyroSample(0f, 0f, 0f, t, Surface.ROTATION_0, out);

        // NaN and +/-Infinity samples must be ignored and not poison accumulator or timestamp
        assertFalse(ctrl.processGyroSample(Float.NaN, -1.0f, 0f, t + STEP_10MS_NS, Surface.ROTATION_0, out));
        assertFalse(ctrl.processGyroSample(0.5f, Float.NaN, 0f, t + STEP_10MS_NS * 2, Surface.ROTATION_0, out));
        assertFalse(ctrl.processGyroSample(Float.POSITIVE_INFINITY, 0f, 0f, t + STEP_10MS_NS * 3, Surface.ROTATION_0, out));
        assertFalse(ctrl.processGyroSample(0f, Float.NEGATIVE_INFINITY, 0f, t + STEP_10MS_NS * 4, Surface.ROTATION_0, out));

        // Subsequent valid sample still computes cleanly (dt = 10ms from original t)
        assertTrue(ctrl.processGyroSample(0.5f, -1.0f, 0f, t + STEP_10MS_NS, Surface.ROTATION_0, out));
        assertEquals(6, out[0]);
        assertEquals(-3, out[1]);
    }

    @Test
    public void outOfOrderTimestampIsIgnoredWithoutRewindingLastTimestamp() {
        GyroMouseController ctrl = new GyroMouseController((GyroMouseController.MouseMoveListener) null);
        ctrl.setDeadzone(0.0f);
        ctrl.setSensitivity(1.0f);
        short[] out = new short[2];

        long t0 = 1_000_000_000L;
        ctrl.processGyroSample(0f, 0f, 0f, t0, Surface.ROTATION_0, out);

        // Out-of-order timestamp (50ms earlier) must be ignored AND not rewind lastTimestampNs
        assertFalse(ctrl.processGyroSample(0f, -1.0f, 0f, t0 - 50_000_000L, Surface.ROTATION_0, out));

        // Next valid sample 10ms after t0 should use dt = 10ms (6 px), NOT 60ms clamped to 50ms (30 px)
        assertTrue(ctrl.processGyroSample(0f, -1.0f, 0f, t0 + STEP_10MS_NS, Surface.ROTATION_0, out));
        assertEquals(6, out[0]);
        assertEquals(0, out[1]);
    }
}
