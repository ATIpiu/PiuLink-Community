package com.limelight.piulink.transfer;

import static org.junit.Assert.*;
import java.util.concurrent.*;
import java.util.concurrent.atomic.AtomicInteger;
import org.junit.Test;

public class SendPowerLeaseTest {
    @Test public void cleanupAfterFailureReleasesEachLockOnce() {
        ScheduledThreadPoolExecutor watchdog = new ScheduledThreadPoolExecutor(1);
        AtomicInteger count = new AtomicInteger();
        try {
            SendPowerLease lease = new SendPowerLease(watchdog, count::incrementAndGet,
                    () -> { count.incrementAndGet(); throw new IllegalStateException(); });
            try (SendPowerLease power = lease) {
                throw new java.io.IOException();
            } catch (java.io.IOException expected) {}
            lease.close();
            assertEquals(2, count.get());
        } finally {
            watchdog.shutdownNow();
        }
    }

    @Test public void unavailableTimeoutFailsSafe() {
        ScheduledThreadPoolExecutor watchdog = new ScheduledThreadPoolExecutor(1);
        watchdog.shutdownNow();
        AtomicInteger count = new AtomicInteger();
        new SendPowerLease(watchdog, null, count::incrementAndGet);
        assertEquals(1, count.get());
    }
}
