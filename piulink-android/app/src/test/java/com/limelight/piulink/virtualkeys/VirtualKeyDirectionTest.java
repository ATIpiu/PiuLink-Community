package com.limelight.piulink.virtualkeys;

import org.junit.Test;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

public class VirtualKeyDirectionTest {
    @Test
    public void centerDeadzoneReleasesAllDirections() {
        VirtualKeyDirection.State s = VirtualKeyDirection.compute(10f, -10f, 100f);
        assertEquals(VirtualKeyDirection.State.NONE, s);
        assertTrue(s.isIdle());
    }

    @Test
    public void cardinalDirectionsActivateSingleKeys() {
        VirtualKeyDirection.State north = VirtualKeyDirection.compute(0f, -60f, 100f);
        assertTrue(north.up);
        assertFalse(north.down);
        assertFalse(north.left);
        assertFalse(north.right);

        VirtualKeyDirection.State south = VirtualKeyDirection.compute(0f, 60f, 100f);
        assertTrue(south.down);
        assertFalse(south.up);

        VirtualKeyDirection.State west = VirtualKeyDirection.compute(-60f, 0f, 100f);
        assertTrue(west.left);
        assertFalse(west.right);

        VirtualKeyDirection.State east = VirtualKeyDirection.compute(60f, 0f, 100f);
        assertTrue(east.right);
        assertFalse(east.left);
    }

    @Test
    public void diagonalsActivateTwoAdjacentKeys() {
        VirtualKeyDirection.State ne = VirtualKeyDirection.compute(50f, -50f, 100f);
        assertTrue(ne.up);
        assertTrue(ne.right);
        assertFalse(ne.down);
        assertFalse(ne.left);

        VirtualKeyDirection.State sw = VirtualKeyDirection.compute(-50f, 50f, 100f);
        assertTrue(sw.down);
        assertTrue(sw.left);
        assertFalse(sw.up);
        assertFalse(sw.right);
    }

    @Test
    public void sectorClassifierMapsEightDirectionsAndDeadzone() {
        float r = 100f;
        assertEquals(VirtualKeyDirection.DIRECTION_NONE, VirtualKeyDirection.computeSector(5f, -5f, r));
        assertEquals(VirtualKeyDirection.DIRECTION_UP, VirtualKeyDirection.computeSector(0f, -60f, r));
        assertEquals(VirtualKeyDirection.DIRECTION_UP_RIGHT, VirtualKeyDirection.computeSector(50f, -50f, r));
        assertEquals(VirtualKeyDirection.DIRECTION_RIGHT, VirtualKeyDirection.computeSector(60f, 0f, r));
        assertEquals(VirtualKeyDirection.DIRECTION_DOWN_RIGHT, VirtualKeyDirection.computeSector(50f, 50f, r));
        assertEquals(VirtualKeyDirection.DIRECTION_DOWN, VirtualKeyDirection.computeSector(0f, 60f, r));
        assertEquals(VirtualKeyDirection.DIRECTION_DOWN_LEFT, VirtualKeyDirection.computeSector(-50f, 50f, r));
        assertEquals(VirtualKeyDirection.DIRECTION_LEFT, VirtualKeyDirection.computeSector(-60f, 0f, r));
        assertEquals(VirtualKeyDirection.DIRECTION_UP_LEFT, VirtualKeyDirection.computeSector(-50f, -50f, r));
    }
}
