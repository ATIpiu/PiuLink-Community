package com.limelight.piulink.transfer;

import android.content.Context;
import android.net.wifi.WifiManager;
import android.os.PowerManager;

import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.ScheduledFuture;
import java.util.concurrent.TimeUnit;

/** Best effort only. Transfers still work on devices without Wi-Fi or wake locks. */
final class SendPowerLease implements AutoCloseable {
    private static final long LIMIT_MS = TimeUnit.MINUTES.toMillis(15);
    private final Runnable releaseCpu;
    private final Runnable releaseWifi;
    private ScheduledFuture<?> timeout;
    private boolean closed;

    @SuppressWarnings("deprecation")
    static SendPowerLease acquire(Context context, ScheduledExecutorService watchdog) {
        Runnable releaseCpu = null, releaseWifi = null;
        try {
            PowerManager manager = (PowerManager) context.getSystemService(Context.POWER_SERVICE);
            if (manager != null) {
                PowerManager.WakeLock lock = manager.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "PiuLink:FileSend");
                lock.setReferenceCounted(false);
                lock.acquire(LIMIT_MS);
                releaseCpu = () -> { if (lock.isHeld()) lock.release(); };
            }
        } catch (RuntimeException ignored) {}
        try {
            WifiManager wifi = (WifiManager) context.getApplicationContext().getSystemService(Context.WIFI_SERVICE);
            if (wifi != null) {
                WifiManager.WifiLock lock = wifi.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "PiuLink:FileSend");
                lock.setReferenceCounted(false);
                lock.acquire();
                releaseWifi = lock::release;
            }
        } catch (RuntimeException ignored) {}
        return new SendPowerLease(watchdog, releaseCpu, releaseWifi);
    }

    SendPowerLease(ScheduledExecutorService watchdog, Runnable releaseCpu, Runnable releaseWifi) {
        this.releaseCpu = releaseCpu;
        this.releaseWifi = releaseWifi;
        try {
            timeout = watchdog.schedule(this::close, LIMIT_MS, TimeUnit.MILLISECONDS);
        } catch (RuntimeException unavailable) {
            close();
        }
    }

    @Override public synchronized void close() {
        if (closed) return;
        closed = true;
        if (timeout != null) timeout.cancel(false);
        try { if (releaseWifi != null) releaseWifi.run(); } catch (RuntimeException ignored) {}
        try { if (releaseCpu != null) releaseCpu.run(); } catch (RuntimeException ignored) {}
    }
}
