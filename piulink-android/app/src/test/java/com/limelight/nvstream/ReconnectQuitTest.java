package com.limelight.nvstream;

import static org.junit.Assert.*;
import java.util.concurrent.atomic.AtomicInteger;
import org.junit.Test;

public class ReconnectQuitTest {
    @Test public void neverOfferQuitWithoutOwnershipOrCertificate() {
        long generation = NvConnection.nextSessionGeneration();
        Runnable quit = () -> fail("unexpected quit");
        assertNull(NvConnection.guardReconnectQuit(false, true, 1, generation, quit));
        assertNull(NvConnection.guardReconnectQuit(true, false, 1, generation, quit));
        assertNull(NvConnection.guardReconnectQuit(true, true, 0, generation, quit));
        assertNull(NvConnection.guardReconnectQuit(true, true, 1, 0, quit));
    }

    @Test public void offerIsInertAndCanOnlyBeConfirmedOnce() {
        AtomicInteger requests = new AtomicInteger();
        Runnable quit = NvConnection.guardReconnectQuit(true, true, 1,
                NvConnection.nextSessionGeneration(), requests::incrementAndGet);
        assertEquals(0, requests.get());
        quit.run();
        quit.run();
        assertEquals(1, requests.get());
    }

    @Test public void staleApprovalCannotEndNextSession() {
        Runnable stale = NvConnection.guardReconnectQuit(true, true, 1,
                NvConnection.nextSessionGeneration(), () -> fail("stale"));
        NvConnection.nextSessionGeneration();
        stale.run();
    }
}
