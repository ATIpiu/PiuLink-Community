package com.limelight.piulink.virtualkeys;

import org.junit.Test;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

public class VirtualMouseDragGestureTest {
    @Test
    public void accumulatesFractionalMovementAcrossSmallUpdates() {
        VirtualMouseDragGesture gesture = new VirtualMouseDragGesture();
        gesture.start(100f, 200f);

        assertFalse(gesture.update(100.2f, 199.8f));
        assertEquals(0, gesture.getDeltaX());
        assertEquals(0, gesture.getDeltaY());

        assertTrue(gesture.update(100.6f, 199.4f));
        assertEquals(1, gesture.getDeltaX());
        assertEquals(-1, gesture.getDeltaY());
    }

    @Test
    public void firstMoveUsesThePointerDownPositionAndResetStopsTracking() {
        VirtualMouseDragGesture gesture = new VirtualMouseDragGesture();
        gesture.start(50f, 50f);

        assertTrue(gesture.update(34f, 57.5f));
        assertEquals(-16, gesture.getDeltaX());
        assertEquals(8, gesture.getDeltaY());

        gesture.reset();
        assertFalse(gesture.update(200f, 200f));
        assertEquals(0, gesture.getDeltaX());
        assertEquals(0, gesture.getDeltaY());
    }
}
