package com.limelight.piulink;

import org.junit.Test;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

public class StreamLayoutEdgeClampTest {

    @Test
    public void defaultMidpointClampsAboveRaisedShortcutBarWhenImeVisible() {
        // Tablet landscape 2272px tall, IME ~1082px + shortcut bar ~105px + 30px clearance = 1217px.
        int windowHeight = 2272;
        int obstruction = 1217;
        int rightDockHeight = 120;
        int leftHandleHeight = 200;

        int rightTop = StreamLayout.computeEdgeControlTopMargin(windowHeight, rightDockHeight, 50, obstruction);
        int leftTop = StreamLayout.computeEdgeControlTopMargin(windowHeight, leftHandleHeight, 50, obstruction);

        assertEquals(windowHeight - obstruction - rightDockHeight, rightTop);
        assertEquals(windowHeight - obstruction - leftHandleHeight, leftTop);
        assertTrue(rightTop + rightDockHeight <= windowHeight - obstruction);
        assertTrue(leftTop + leftHandleHeight <= windowHeight - obstruction);
    }

    @Test
    public void restoresOriginalMidpointWhenImeCloses() {
        int windowHeight = 2272;
        int barOnlyObstruction = 135;
        int rightDockHeight = 120;

        int topWithBarOnly = StreamLayout.computeEdgeControlTopMargin(windowHeight, rightDockHeight, 50, barOnlyObstruction);
        int topNoObstruction = StreamLayout.computeEdgeControlTopMargin(windowHeight, rightDockHeight, 50, 0);

        assertEquals(topNoObstruction, topWithBarOnly);
        assertEquals((windowHeight - rightDockHeight) * 50 / 100, topWithBarOnly);
    }

    @Test
    public void highAnchorDoesNotJumpWhenAlreadyAboveObstruction() {
        int windowHeight = 2272;
        int obstruction = 1217;
        int rightDockHeight = 120;

        int top = StreamLayout.computeEdgeControlTopMargin(windowHeight, rightDockHeight, 20, obstruction);
        assertEquals((windowHeight - rightDockHeight) * 20 / 100, top);
    }

    @Test
    public void tallRightDockShrinksToFitAboveObstruction() {
        int windowHeight = 1000;
        int obstruction = 680;
        int minButtonHeight = 100;

        int maxHeight = StreamLayout.computeEdgeControlMaxHeight(windowHeight, minButtonHeight, obstruction);
        assertEquals(320, maxHeight);
    }
}
