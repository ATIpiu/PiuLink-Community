package com.limelight.binding.video;

import org.junit.Test;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

public class VideoRenderWatchdogTest {

    @Test
    public void detectsStallWhenBuffersKeepSubmittingAfterRenderCallbackStops() {
        VideoRenderWatchdog watchdog = new VideoRenderWatchdog(true);

        // Initial frames submit and render normally.
        assertTrue(watchdog.noteFrameSubmitted(1_000L));
        watchdog.noteFrameRendered(1_016L);
        assertTrue(watchdog.isRenderCallbackObserved());
        assertEquals(0L, watchdog.getEffectiveRenderAgeMs(1_016L));

        // Surface freezes: releaseOutputBuffer keeps calling noteFrameSubmitted every 16ms,
        // but OnFrameRenderedListener stops firing.
        for (long t = 1_032L; t <= 6_500L; t += 16L) {
            assertFalse(
                    "Submission alone must not clear stall recovery once render callback is active",
                    watchdog.noteFrameSubmitted(t)
            );
        }

        long effectiveAgeMs = watchdog.getEffectiveRenderAgeMs(6_500L);
        long submittedAgeMs = watchdog.getLastSubmittedFrameAgeMs(6_500L);
        assertTrue("Submitted age remains fresh (~0ms)", submittedAgeMs < 100L);
        assertTrue("Effective render age must exceed 5000ms stall threshold, got " + effectiveAgeMs,
                effectiveAgeMs >= 5_000L);

        // Recovery succeeds and OnFrameRenderedListener fires again.
        watchdog.noteFrameRendered(6_600L);
        assertEquals(10L, watchdog.getEffectiveRenderAgeMs(6_610L));
    }

    @Test
    public void degradesGracefullyToSubmissionClockWhenDeviceNeverFiresCallback() {
        VideoRenderWatchdog watchdog = new VideoRenderWatchdog(true);

        // API 23+ device whose codec never delivers OnFrameRenderedListener callbacks.
        assertTrue(watchdog.noteFrameSubmitted(1_000L));
        assertTrue(watchdog.noteFrameSubmitted(6_500L));
        assertFalse(watchdog.isRenderCallbackObserved());
        assertEquals(16L, watchdog.getEffectiveRenderAgeMs(6_516L));

        // Still detects real stall if submissions themselves stop.
        assertEquals(5_500L, watchdog.getEffectiveRenderAgeMs(12_000L));
    }

    @Test
    public void apiBelow23AlwaysUsesSubmissionClock() {
        VideoRenderWatchdog watchdog = new VideoRenderWatchdog(false);
        assertTrue(watchdog.noteFrameSubmitted(2_000L));
        assertEquals(50L, watchdog.getEffectiveRenderAgeMs(2_050L));
        assertEquals(5_100L, watchdog.getEffectiveRenderAgeMs(7_100L));
    }
}
