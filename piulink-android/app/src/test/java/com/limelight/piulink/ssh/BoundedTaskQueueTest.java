package com.limelight.piulink.ssh;

import org.junit.Test;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import static org.junit.Assert.*;

public class BoundedTaskQueueTest {
    @Test public void blockedConnectionHasBoundedBacklogAndDisconnectClearsIt() throws Exception {
        BoundedTaskQueue queue = new BoundedTaskQueue(1);
        CountDownLatch started = new CountDownLatch(1), unblock = new CountDownLatch(1), completed = new CountDownLatch(1);
        AtomicBoolean staleRan = new AtomicBoolean();
        try {
            assertTrue(queue.submit(() -> {
                started.countDown();
                try { unblock.await(); } catch (InterruptedException e) { Thread.currentThread().interrupt(); }
            }));
            assertTrue(started.await(3, TimeUnit.SECONDS));
            assertTrue(queue.submit(() -> staleRan.set(true)));
            assertFalse(queue.submit(() -> fail("Rejected work must not execute on the UI thread")));
            queue.clearPending();
            assertTrue(queue.submit(completed::countDown));
            unblock.countDown();
            assertTrue(completed.await(3, TimeUnit.SECONDS));
            assertFalse(staleRan.get());
        } finally { unblock.countDown(); queue.shutdownNow(); }
        assertFalse(queue.submit(() -> fail("Closed queue accepted work")));
    }

    @Test public void submitLatestCoalescesWhileFullAndEmitsFinalResizeAfterDrain() throws Exception {
        BoundedTaskQueue queue = new BoundedTaskQueue(1);
        CountDownLatch blockerStarted = new CountDownLatch(1);
        CountDownLatch unblock = new CountDownLatch(1);
        CountDownLatch finalResizeRan = new CountDownLatch(1);
        AtomicBoolean droppedIntermediate = new AtomicBoolean();
        AtomicBoolean queuedWorkRan = new AtomicBoolean();
        java.util.concurrent.atomic.AtomicInteger observedResize = new java.util.concurrent.atomic.AtomicInteger();
        try {
            // Fill running slot + 1-element queue so normal submit() rejects.
            assertTrue(queue.submit(() -> {
                blockerStarted.countDown();
                try { unblock.await(); } catch (InterruptedException e) { Thread.currentThread().interrupt(); }
            }));
            assertTrue(blockerStarted.await(3, TimeUnit.SECONDS));
            assertTrue(queue.submit(() -> queuedWorkRan.set(true)));
            assertFalse(queue.submit(() -> fail("Queue must be full")));

            // Submit two resizes while queue is full; only the last one should run after drain.
            assertTrue(queue.submitLatest(() -> {
                droppedIntermediate.set(true);
                observedResize.set(1);
            }));
            assertTrue(queue.submitLatest(() -> {
                observedResize.set(2);
                finalResizeRan.countDown();
            }));

            unblock.countDown();
            assertTrue("Final coalesced resize must run after queue drains",
                    finalResizeRan.await(3, TimeUnit.SECONDS));
            assertTrue(queuedWorkRan.get());
            assertFalse("Superseded resize should be coalesced away", droppedIntermediate.get());
            assertEquals(2, observedResize.get());
        } finally {
            unblock.countDown();
            queue.shutdownNow();
        }
        assertFalse(queue.submitLatest(() -> fail("Closed queue accepted latest task")));
    }

    @Test public void clearPendingDropsPendingLatestTask() throws Exception {
        BoundedTaskQueue queue = new BoundedTaskQueue(1);
        CountDownLatch started = new CountDownLatch(1);
        CountDownLatch unblock = new CountDownLatch(1);
        CountDownLatch afterClearRan = new CountDownLatch(1);
        AtomicBoolean staleLatestRan = new AtomicBoolean();
        try {
            assertTrue(queue.submit(() -> {
                started.countDown();
                try { unblock.await(); } catch (InterruptedException e) { Thread.currentThread().interrupt(); }
            }));
            assertTrue(started.await(3, TimeUnit.SECONDS));
            assertTrue(queue.submit(() -> {}));
            assertTrue(queue.submitLatest(() -> staleLatestRan.set(true)));

            queue.clearPending();
            assertTrue(queue.submit(afterClearRan::countDown));
            unblock.countDown();

            assertTrue(afterClearRan.await(3, TimeUnit.SECONDS));
            assertFalse(staleLatestRan.get());
        } finally {
            unblock.countDown();
            queue.shutdownNow();
        }
    }
}
