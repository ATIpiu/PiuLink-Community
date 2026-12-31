package com.limelight.piulink.virtualkeys;

import org.junit.Test;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

public class VirtualCameraLookGestureTest {
    @Test
    public void accumulatesSubPixelFractionalMovementAcrossSwipes() {
        VirtualCameraLookGesture gesture = new VirtualCameraLookGesture();
        gesture.start(100f, 200f);
        assertTrue(gesture.isTracking());

        // Sub-pixel movement of 0.4px does not emit yet, but carries remainder.
        assertFalse(gesture.update(100.4f, 200.4f, 1.0f, false, false));
        // Second 0.4px brings cumulative movement to 0.8px -> rounds to +1px.
        assertTrue(gesture.update(100.8f, 200.8f, 1.0f, false, false));
        assertEquals(1, gesture.getDeltaX());
        assertEquals(1, gesture.getDeltaY());
    }

    @Test
    public void appliesSensitivityScalingAndClampsOutOfRangeSensitivity() {
        VirtualCameraLookGesture gesture = new VirtualCameraLookGesture();
        gesture.start(0f, 0f);

        assertTrue(gesture.update(10f, -5f, 2.0f, false, false));
        assertEquals(20, gesture.getDeltaX());
        assertEquals(-10, gesture.getDeltaY());

        // Sensitivity above MAX_CAMERA_SENSITIVITY (3.0) clamps to 3.0.
        assertTrue(gesture.update(20f, -5f, 99.0f, false, false));
        assertEquals(30, gesture.getDeltaX());
        assertEquals(0, gesture.getDeltaY());

        // Sensitivity below MIN_CAMERA_SENSITIVITY (0.3) clamps to 0.3.
        assertTrue(gesture.update(30f, -5f, 0.01f, false, false));
        assertEquals(3, gesture.getDeltaX());
    }

    @Test
    public void respectsAxisInversionFlags() {
        VirtualCameraLookGesture gesture = new VirtualCameraLookGesture();
        gesture.start(50f, 50f);

        assertTrue(gesture.update(60f, 70f, 1.0f, true, false));
        assertEquals(-10, gesture.getDeltaX());
        assertEquals(20, gesture.getDeltaY());

        assertTrue(gesture.update(70f, 80f, 1.0f, false, true));
        assertEquals(10, gesture.getDeltaX());
        assertEquals(-10, gesture.getDeltaY());
    }

    @Test
    public void resetStopsTrackingAndClearsState() {
        VirtualCameraLookGesture gesture = new VirtualCameraLookGesture();
        gesture.start(10f, 10f);
        gesture.reset();

        assertFalse(gesture.isTracking());
        assertFalse(gesture.update(50f, 50f, 1.0f, false, false));
        assertEquals(0, gesture.getDeltaX());
        assertEquals(0, gesture.getDeltaY());
    }
}
