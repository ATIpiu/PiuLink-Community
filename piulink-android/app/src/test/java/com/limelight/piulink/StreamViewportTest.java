package com.limelight.piulink;

import org.junit.Test;
import static org.junit.Assert.*;

public class StreamViewportTest {
    @Test public void localMotionPansBeforeNextHostSampleAndAnimationUsesFrameTime() {
        StreamViewport v = new StreamViewport();
        v.layout(1000,600,0,0,1000,600,false);
        v.pinch(2,500,300);
        assertFalse(v.movePointer(.1f,0));
        v.position(.65f,.5f,false);
        float start = v.x;
        assertTrue(v.movePointer(.1f,0));
        assertTrue(v.x < start);
        float first = StreamViewport.approach(start,v.x,8,24);
        assertTrue(first < start && first > v.x);
        assertEquals(StreamViewport.approach(start,v.x,16,24), StreamViewport.approach(first,v.x,8,24), .001f);
        v.layout(1000,600,0,0,1000,300,true);
        assertFalse(v.movePointer(.1f,0));
    }
    @Test public void caretMovesWithLinesAndKeyboardHeightThenRestoresZoom() {
        StreamViewport v = new StreamViewport();
        v.layout(1200,800,0,0,1200,800,false);
        v.pinch(2f,300,600);
        float x = v.x, y = v.y;
        v.layout(1200,800,0,0,1200,400,true);
        // Without a reported caret, manual IME keeps full-width scale instead of shrinking into letterboxes.
        assertTrue(v.scale >= 1.0f);
        v.position(.5f,.92f,true);
        float caret = .92f*800*v.scale+v.y;
        assertTrue(caret >= 0 && caret <= 350);
        v.position(.5f,.1f,true);
        v.layout(1200,800,0,0,1200,300,true);
        caret = .1f*800*v.scale+v.y;
        assertTrue(caret >= 0 && caret < 300);
        v.layout(1200,800,0,0,1200,800,false);
        assertEquals(2f,v.scale,0); assertEquals(x,v.x,0); assertEquals(y,v.y,0);
    }

    @Test public void keepKeyboardZoomPreservesScaleAndPanWhileKeyboardOpen() {
        StreamViewport v = new StreamViewport();
        v.setKeepKeyboardZoom(true);
        v.layout(1200,800,0,0,1200,800,false);
        v.pinch(2f,300,600);
        float x = v.x, y = v.y;
        v.layout(1200,800,0,0,1200,400,true);
        assertEquals(2f,v.scale,0.001f);
        v.position(.5f,.92f,true);
        assertEquals(2f,v.scale,0.001f);
        v.layout(1200,800,0,0,1200,800,false);
        assertEquals(2f,v.scale,0.001f);
        assertEquals(x,v.x,0.001f);
        assertEquals(y,v.y,0.001f);
    }

    @Test public void zoomStaysAtFingersThenFollowsPointerAtEachEdge() {
        StreamViewport v = new StreamViewport();
        v.layout(1000,600,0,-100,1000,700,false);
        v.pinch(2f,300,200);
        assertEquals(300,300*v.scale+v.x,0);
        v.position(.3f,.4f,false);
        v.position(.97f,.98f,false);
        assertTrue(.97f*2000+v.x<=1000 && .98f*1200+v.y<=700);
        v.position(.02f,.02f,false);
        assertTrue(.02f*2000+v.x>=0 && .02f*1200+v.y>=-100);
        v.pinch(.1f,300,200);
        assertEquals(1f,v.scale,0); assertEquals(0f,v.x,0); assertEquals(0f,v.y,0);
    }

    @Test public void zoomLockBlocksPinchButKeepsCurrentZoomAndPan() {
        StreamViewport v = new StreamViewport();
        v.layout(1000,600,0,0,1000,600,false);
        v.setZoomLocked(true);
        v.pinch(2f,500,300);
        assertEquals(1f,v.scale,0f);
        v.setZoomLocked(false);
        v.pinch(2f,300,200);
        float x = v.x, y = v.y;
        v.setZoomLocked(true);
        v.pinch(0.5f,500,300);
        v.pinch(1.5f,100,100);
        assertEquals(2f,v.scale,0f);
        assertEquals(x,v.x,0f);
        assertEquals(y,v.y,0f);
        v.pan(20f,10f);
        assertEquals(x+20f,v.x,0.001f);
        assertEquals(y+10f,v.y,0.001f);
        v.setZoomLocked(false);
        v.pinch(0.5f,300,200);
        assertEquals(1f,v.scale,0f);
    }

    @Test public void keyboardWithoutKeepZoomResetsViewAndRestoresWithoutGesture() {
        StreamViewport v = new StreamViewport();
        v.layout(1200,800,0,0,1200,800,false);
        v.pinch(2f,300,600);
        float x = v.x, y = v.y;
        v.layout(1200,800,0,0,1200,400,true);
        // Keeping zoom off must not silently keep the previous 2x zoom.
        assertEquals(1f,v.scale,0.00001f);
        assertEquals(0f,v.x,0f);
        assertEquals(-200f,v.y,0f);
        // A plain pan on the minimum auto view must not edit the saved state.
        v.pan(0f,20f);
        assertEquals(1f,v.scale,0.00001f);
        assertEquals(0f,v.x,0f);
        assertEquals(-200f,v.y,0f);
        v.position(.5f,.3f,true);
        assertEquals(1.35f,v.scale,0.00001f);
        float caret = .3f*800*v.scale+v.y;
        assertTrue(caret >= 0 && caret <= 400);
        v.layout(1200,800,0,0,1200,800,false);
        assertEquals(2f,v.scale,0f);
        assertEquals(x,v.x,0f);
        assertEquals(y,v.y,0f);
    }

    @Test public void pinchingToMinimumWithAutoKeyboardIsStable() {
        StreamViewport v = new StreamViewport();
        v.layout(1200,800,0,0,1200,800,false);
        v.pinch(2f,300,600);
        v.layout(1200,800,0,0,1200,400,true);
        v.position(.5f,.3f,true);
        assertEquals(1.35f,v.scale,0.00001f);
        float anchorX = 520f, anchorY = 260f;
        float contentX = (anchorX-v.x)/v.scale;
        float contentY = (anchorY-v.y)/v.scale;
        // Start from the displayed 1.35x, not the saved pre-keyboard 2x.
        v.pinch(.8f,anchorX,anchorY);
        assertEquals(1.08f,v.scale,0.00001f);
        assertEquals(anchorX,contentX*v.scale+v.x,0.02f);
        assertEquals(anchorY,contentY*v.scale+v.y,0.02f);
        // Reaching 1x centers in the available area without a vertical jump.
        v.pinch(.5f,anchorX,anchorY);
        assertEquals(1f,v.scale,0f);
        assertEquals(0f,v.x,0f);
        assertEquals(-200f,v.y,0f);
        // Further inward pinches at minimum are idempotent: no jitter/right drift.
        for (int i=0;i<3;i++) {
            v.pinch(.5f,900f,120f);
            assertEquals(1f,v.scale,0f);
            assertEquals(0f,v.x,0f);
            assertEquals(-200f,v.y,0f);
        }
        v.layout(1200,800,0,0,1200,800,false);
        assertEquals(1f,v.scale,0f);
        assertEquals(0f,v.x,0f);
        assertEquals(0f,v.y,0f);
    }

    @Test public void maxZoomReachesSixteenAndPinsFingerFocalPoint() {
        StreamViewport v = new StreamViewport();
        v.layout(1000, 600, 0, 0, 1000, 600, false);

        float anchorX = 760f;
        float anchorY = 420f;
        // Remote pixel under fingers before zoom (at 1x, x=0, y=0) is (760, 420).
        v.pinch(2.5f, anchorX, anchorY);
        assertEquals(2.5f, v.scale, 0.0001f);
        assertEquals(anchorX, anchorX * v.scale + v.x, 0.01f);
        assertEquals(anchorY, anchorY * v.scale + v.y, 0.01f);

        // Pinch further up to MAX_ZOOM (16.0f) and verify clamping & focal stability.
        v.pinch(8.0f, anchorX, anchorY);
        assertEquals(StreamViewport.MAX_ZOOM, v.scale, 0.0001f);
        assertEquals(16f, v.scale, 0.0001f);
        assertEquals(anchorX, anchorX * v.scale + v.x, 0.01f);
        assertEquals(anchorY, anchorY * v.scale + v.y, 0.01f);

        float clampedX = v.x;
        float clampedY = v.y;
        // Further outward pinch at MAX_ZOOM must not drift pan offset.
        v.pinch(1.5f, 200f, 100f);
        assertEquals(StreamViewport.MAX_ZOOM, v.scale, 0.0001f);
        assertEquals(clampedX, v.x, 0.0001f);
        assertEquals(clampedY, v.y, 0.0001f);

        // Non-finite anchors are ignored.
        v.pinch(0.5f, Float.NaN, 100f);
        v.pinch(0.5f, 100f, Float.POSITIVE_INFINITY);
        assertEquals(StreamViewport.MAX_ZOOM, v.scale, 0.0001f);
        assertEquals(clampedX, v.x, 0.0001f);
        assertEquals(clampedY, v.y, 0.0001f);
    }

    @Test public void pinchAnchoredAtPreviousMidpointPlusPanTracksMovingFingersAndClampsBounds() {
        StreamViewport v = new StreamViewport();
        v.layout(1000, 600, 0, 0, 1000, 600, false);

        // Fingers start at (300, 200), spread 2x while midpoint shifts to (340, 230).
        float prevMidX = 300f, prevMidY = 200f;
        float nextMidX = 340f, nextMidY = 230f;
        float contentX = (prevMidX - v.x) / v.scale;
        float contentY = (prevMidY - v.y) / v.scale;

        v.pinch(2.0f, prevMidX, prevMidY);
        v.pan(nextMidX - prevMidX, nextMidY - prevMidY);

        assertEquals(2.0f, v.scale, 0.0001f);
        assertEquals(nextMidX, contentX * v.scale + v.x, 0.01f);
        assertEquals(nextMidY, contentY * v.scale + v.y, 0.01f);

        // Zoom near top-left corner and pan past edge: bounds stay clamped with 25% min visible.
        v.pinch(8.0f, 20f, 20f);
        assertEquals(16.0f, v.scale, 0.0001f);
        v.pan(99999f, 99999f);
        assertEquals(1000f - 250f, v.x, 0.0001f);
        assertEquals(600f - 150f, v.y, 0.0001f);

        // Pan to bottom-right extreme: clamped to start + minVisible - size.
        v.pan(-99999f, -99999f);
        assertEquals(250f - 1000f * 16.0f, v.x, 0.0001f);
        assertEquals(150f - 600f * 16.0f, v.y, 0.0001f);

        // Zooming back to 1x resets pan cleanly to origin.
        v.pinch(0.05f, 500f, 300f);
        assertEquals(1.0f, v.scale, 0.0001f);
        assertEquals(0f, v.x, 0.0001f);
        assertEquals(0f, v.y, 0.0001f);
    }

    @Test public void portraitTaskbarPinchPreservesBlackBarAndZoomsToSixteen() {
        StreamViewport v = new StreamViewport();
        // Portrait phone 1080x2400 with centered 16:9 video 1080x608 (top=-896, bottom=1504).
        v.layout(1080f, 608f, 0f, -896f, 1080f, 1504f, false);
        float anchorX = 540f;
        float anchorY = 580f;

        float[] targets = {2f, 5f, 12f, 16f};
        float prevScale = 1f;
        for (float target : targets) {
            v.pinch(target / prevScale, anchorX, anchorY);
            prevScale = target;
            assertEquals(target, v.scale, 0.001f);
            assertEquals(anchorY, anchorY * v.scale + v.y, 0.05f);
            float videoBottom = 608f * v.scale + v.y;
            assertTrue("expected preserved bottom black bar at " + target + "x, got " + videoBottom,
                    videoBottom < 1504f - 450f);
        }
        assertEquals(16f, v.scale, 0.001f);

        // Panning taskbar upward into mid-screen keeps bottom black bar preserved.
        v.pan(0f, -200f);
        assertTrue(608f * v.scale + v.y < 1504f - 650f);

        // Pinching back down to 1x cleanly resets (x, y) to (0, 0).
        v.pinch(1f / 16f, anchorX, anchorY);
        assertEquals(1f, v.scale, 0.0001f);
        assertEquals(0f, v.x, 0.0001f);
        assertEquals(0f, v.y, 0.0001f);
    }
}
