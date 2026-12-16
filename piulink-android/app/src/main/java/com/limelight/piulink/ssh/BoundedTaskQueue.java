package com.limelight.piulink.ssh;

import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;

/** Never runs blocking network writes on the caller and never grows without a bound. */
final class BoundedTaskQueue {
    private final Object latestLock = new Object();
    private Runnable pendingLatest;
    private boolean latestScheduled;
    private final ThreadPoolExecutor executor;

    BoundedTaskQueue(int capacity) {
        executor = new ThreadPoolExecutor(1, 1, 0, TimeUnit.MILLISECONDS,
                new ArrayBlockingQueue<>(capacity)) {
            @Override
            protected void afterExecute(Runnable r, Throwable t) {
                super.afterExecute(r, t);
                synchronized (latestLock) {
                    tryScheduleLatestLocked();
                }
            }
        };
    }

    boolean submit(Runnable task) {
        try { executor.execute(task); return true; }
        catch (RejectedExecutionException e) { return false; }
    }

    /**
     * Submits a latest-wins coalesced task (such as terminal resize). If the bounded queue is
     * currently full, the latest task is retained and automatically emitted once the queue drains
     * instead of being silently dropped.
     */
    boolean submitLatest(Runnable task) {
        if (task == null || executor.isShutdown()) return false;
        synchronized (latestLock) {
            if (executor.isShutdown()) return false;
            pendingLatest = task;
            tryScheduleLatestLocked();
            return true;
        }
    }

    private void tryScheduleLatestLocked() {
        if (latestScheduled || pendingLatest == null || executor.isShutdown()) {
            return;
        }
        try {
            executor.execute(this::drainLatest);
            latestScheduled = true;
        } catch (RejectedExecutionException ignored) {
            // Queue is full; afterExecute() will re-attempt once a queued task finishes.
        }
    }

    private void drainLatest() {
        Runnable task;
        synchronized (latestLock) {
            task = pendingLatest;
            pendingLatest = null;
            latestScheduled = false;
        }
        if (task != null) {
            task.run();
        }
    }

    void clearPending() {
        synchronized (latestLock) {
            pendingLatest = null;
            latestScheduled = false;
        }
        executor.getQueue().clear();
    }

    void shutdownNow() {
        synchronized (latestLock) {
            pendingLatest = null;
            latestScheduled = false;
        }
        executor.shutdownNow();
    }
}
