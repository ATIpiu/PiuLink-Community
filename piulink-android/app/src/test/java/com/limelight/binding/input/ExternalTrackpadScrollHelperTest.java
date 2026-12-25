package com.limelight.binding.input;

import android.view.MotionEvent;

import org.junit.Test;

import java.util.ArrayList;
import java.util.List;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

public class ExternalTrackpadScrollHelperTest {
    private static final class RecordingSink implements ExternalTrackpadScrollHelper.ScrollSink {
        final List<short[]> events = new ArrayList<>();

        @Override
        public void onScroll(short verticalHighRes, short horizontalHighRes) {
            events.add(new short[]{verticalHighRes, horizontalHighRes});
        }

        int totalVertical() {
            int sum = 0;
            for (short[] e : events) sum += e[0];
            return sum;
        }

        int totalHorizontal() {
            int sum = 0;
            for (short[] e : events) sum += e[1];
            return sum;
        }
    }

    @Test
    public void actionScrollAccumulatesSubUnitFractionalTrackpadDeltas() {
        ExternalTrackpadScrollHelper helper = new ExternalTrackpadScrollHelper();
        RecordingSink sink = new RecordingSink();

        // 0.004 * 120 = 0.48 per event; previously cast to (short) 0 and dropped.
        for (int i = 0; i < 10; i++) {
            helper.onActionScroll(0.004f, -0.004f, sink);
        }

        assertEquals(4, sink.totalVertical());
        assertEquals(-4, sink.totalHorizontal());
    }

    @Test
    public void actionScrollPreservesStandardMouseWheelDetent() {
        ExternalTrackpadScrollHelper helper = new ExternalTrackpadScrollHelper();
        RecordingSink sink = new RecordingSink();

        helper.onActionScroll(1.0f, 0.0f, sink);
        helper.onActionScroll(-1.0f, 0.0f, sink);

        assertEquals(2, sink.events.size());
        assertEquals(120, sink.events.get(0)[0]);
        assertEquals(0, sink.events.get(0)[1]);
        assertEquals(-120, sink.events.get(1)[0]);
        assertEquals(0, sink.events.get(1)[1]);
    }

    @Test
    public void twoFingerSwipeTranslatesGestureAxesWithCorrectSigns() {
        ExternalTrackpadScrollHelper helper = new ExternalTrackpadScrollHelper();
        RecordingSink sink = new RecordingSink();
        float scrollFactor = 120f; // 1 px = 1 high-res unit

        helper.onTwoFingerSwipe(MotionEvent.ACTION_DOWN, 500f, 500f, 0f, 0f, scrollFactor, scrollFactor, sink);
        // Positive AXIS_GESTURE_SCROLL_Y_DISTANCE = scroll down -> negative WHEEL_DELTA.
        // Positive AXIS_GESTURE_SCROLL_X_DISTANCE = scroll right -> positive HWHEEL.
        helper.onTwoFingerSwipe(MotionEvent.ACTION_MOVE, 500f, 440f, 30f, 60f, scrollFactor, scrollFactor, sink);
        helper.onTwoFingerSwipe(MotionEvent.ACTION_UP, 500f, 440f, 0f, 0f, scrollFactor, scrollFactor, sink);

        assertEquals(1, sink.events.size());
        assertEquals(-60, sink.events.get(0)[0]);
        assertEquals(30, sink.events.get(0)[1]);
    }

    @Test
    public void twoFingerSwipeFallsBackToPositionDeltaWhenGestureAxesAreZero() {
        ExternalTrackpadScrollHelper helper = new ExternalTrackpadScrollHelper();
        RecordingSink sink = new RecordingSink();
        float scrollFactor = 120f;

        helper.onTwoFingerSwipe(MotionEvent.ACTION_DOWN, 500f, 500f, 0f, 0f, scrollFactor, scrollFactor, sink);
        // Finger moves down by 40px -> prevY - currY = -40 -> scroll up (+40 WHEEL_DELTA).
        helper.onTwoFingerSwipe(MotionEvent.ACTION_MOVE, 520f, 540f, 0f, 0f, scrollFactor, scrollFactor, sink);
        helper.onTwoFingerSwipe(MotionEvent.ACTION_UP, 520f, 540f, 0f, 0f, scrollFactor, scrollFactor, sink);

        assertEquals(40, sink.totalVertical());
        assertEquals(-20, sink.totalHorizontal());
    }

    @Test
    public void capturedTouchpadSingleFingerDoesNotSuppressCursorOrScroll() {
        ExternalTrackpadScrollHelper helper = new ExternalTrackpadScrollHelper();
        RecordingSink sink = new RecordingSink();

        assertFalse(helper.onTouchpadPointerEvent(
                MotionEvent.ACTION_DOWN, 1, 0, 100f, 100f, -1, 0f, 0f, 1f, 1f, sink));
        assertFalse(helper.onTouchpadPointerEvent(
                MotionEvent.ACTION_MOVE, 1, 0, 140f, 120f, -1, 0f, 0f, 1f, 1f, sink));
        assertFalse(helper.onTouchpadPointerEvent(
                MotionEvent.ACTION_UP, 1, 0, 140f, 120f, -1, 0f, 0f, 1f, 1f, sink));

        assertTrue(sink.events.isEmpty());
    }

    @Test
    public void capturedTouchpadTwoFingerScrollsAndSuppressesCursorUntilAllFingersLift() {
        ExternalTrackpadScrollHelper helper = new ExternalTrackpadScrollHelper();
        RecordingSink sink = new RecordingSink();

        // Single finger lands
        assertFalse(helper.onTouchpadPointerEvent(
                MotionEvent.ACTION_DOWN, 1, 0, 100f, 100f, -1, 0f, 0f, 1f, 1f, sink));
        // Second finger lands -> enter two-finger scroll mode
        assertTrue(helper.onTouchpadPointerEvent(
                MotionEvent.ACTION_POINTER_DOWN, 2, 0, 100f, 100f, 1, 200f, 100f, 1f, 1f, sink));
        // Both fingers drag up by 50 units and left by 20 units
        assertTrue(helper.onTouchpadPointerEvent(
                MotionEvent.ACTION_MOVE, 2, 0, 80f, 50f, 1, 180f, 50f, 1f, 1f, sink));
        // One finger lifts -> still suppress cursor jump while remaining finger slides
        assertTrue(helper.onTouchpadPointerEvent(
                MotionEvent.ACTION_POINTER_UP, 2, 0, 80f, 50f, 1, 180f, 50f, 1f, 1f, sink));
        assertTrue(helper.onTouchpadPointerEvent(
                MotionEvent.ACTION_MOVE, 1, 0, 95f, 65f, -1, 0f, 0f, 1f, 1f, sink));
        // Last finger lifts -> completes suppressed gesture
        assertTrue(helper.onTouchpadPointerEvent(
                MotionEvent.ACTION_UP, 1, 0, 95f, 65f, -1, 0f, 0f, 1f, 1f, sink));
        // Next single-finger touch resumes normal cursor movement
        assertFalse(helper.onTouchpadPointerEvent(
                MotionEvent.ACTION_DOWN, 1, 2, 100f, 100f, -1, 0f, 0f, 1f, 1f, sink));

        assertEquals(-50, sink.totalVertical());
        assertEquals(20, sink.totalHorizontal());
    }

    @Test
    public void computeTouchpadScalePrefersPhysicalResolutionThenAxisRangeThenFallback() {
        // 40 units/mm * 7 mm = 280 units per 120 high-res detent
        assertEquals(120f / 280f,
                ExternalTrackpadScrollHelper.computeTouchpadHighResPerUnit(40f, 4000f, 160f), 1e-5f);
        // No resolution -> 10% of 1000 = 100 units per 120 high-res detent
        assertEquals(1.2f,
                ExternalTrackpadScrollHelper.computeTouchpadHighResPerUnit(0f, 1000f, 160f), 1e-5f);
        // No range -> fallback scroll factor
        assertEquals(120f / 160f,
                ExternalTrackpadScrollHelper.computeTouchpadHighResPerUnit(0f, 0f, 160f), 1e-5f);
    }
}
