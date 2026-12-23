package com.limelight.piulink.virtualkeys;

import org.junit.Test;

import static org.junit.Assert.assertEquals;

public class VirtualScrollGestureTest {
    @Test
    public void draggingUpProducesPositiveScrollClicks() {
        VirtualScrollGesture gesture = new VirtualScrollGesture();
        assertEquals(0, gesture.consume(-5f, 10f));
        assertEquals(1, gesture.consume(-10f, 10f));
        assertEquals(0, gesture.consume(-3f, 10f));
        assertEquals(1, gesture.consume(-2f, 10f));
    }

    @Test
    public void draggingDownProducesNegativeScrollClicks() {
        VirtualScrollGesture gesture = new VirtualScrollGesture();
        assertEquals(0, gesture.consume(6f, 10f));
        assertEquals(-1, gesture.consume(8f, 10f));
        assertEquals(0, gesture.consume(5f, 10f));
        assertEquals(-1, gesture.consume(1f, 10f));
    }

    @Test
    public void largeSwipeEmitsMultipleClicksAndResetClearsAccumulator() {
        VirtualScrollGesture gesture = new VirtualScrollGesture();
        assertEquals(3, gesture.consume(-35f, 10f));
        gesture.reset();
        assertEquals(0, gesture.consume(-9f, 10f));
    }

    @Test
    public void invalidThresholdOrZeroDeltaDoesNothing() {
        VirtualScrollGesture gesture = new VirtualScrollGesture();
        assertEquals(0, gesture.consume(-100f, 0f));
        assertEquals(0, gesture.consume(0f, 10f));
    }

    @Test
    public void hugeSwipeIsCappedInBothDirections() {
        VirtualScrollGesture gesture = new VirtualScrollGesture();
        assertEquals(120, gesture.consume(-5000f, 10f));
        gesture.reset();
        assertEquals(-120, gesture.consume(5000f, 10f));
    }
}
