package com.limelight.nvstream;

import com.limelight.piulink.access.DeviceAccessFlow;
import org.junit.Test;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

public class NvConnectionLifecycleTest {
    @Test
    public void restartAfterBackgroundStopAllocatesFreshGeneration() {
        NvConnection conn = new NvConnection();
        int initialGen = conn.currentLifecycleGeneration();
        assertFalse(conn.isStopped(initialGen));

        // Simulate surfaceDestroyed -> stopConnection() during background streaming.
        int stopGen = conn.requestStop();
        assertEquals(initialGen, stopGen);
        assertTrue(conn.isStopped(initialGen));

        // Simulate surfaceChanged -> conn.start() when returning to foreground.
        int restartGen = conn.beginStartGeneration(false);
        assertTrue(restartGen > stopGen);
        assertFalse(conn.isStopped(restartGen));
        assertTrue(conn.isStopped(stopGen));

        // Subsequent stop cancels the restarted generation cleanly.
        int secondStopGen = conn.requestStop();
        assertEquals(restartGen, secondStopGen);
        assertTrue(conn.isStopped(restartGen));
    }

    @Test
    public void permitLeasePreservesOriginalIssuedTimestamp() {
        DeviceAccessFlow.PermitLease lease = new DeviceAccessFlow.PermitLease("permit-token", 12_345L);
        assertEquals("permit-token", lease.value);
        assertEquals(12_345L, lease.issuedAtElapsedMs);
    }
}
