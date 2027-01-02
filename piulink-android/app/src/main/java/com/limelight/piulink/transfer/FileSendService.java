package com.limelight.piulink.transfer;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;

import com.limelight.LimeLog;
import com.limelight.R;

/**
 * Keeps this process foreground only while sending to a connected PC. No listener,
 * URI, token, or file name is passed through the service or notification.
 */
public final class FileSendService extends Service {
    private static final String CHANNEL = "piulink-send";
    private static final int NOTIFICATION = 48014;
    private static final Object LOCK = new Object();
    private static int senders;
    private static FileSendService current;
    private int latestStart;

    static final class Lease implements AutoCloseable {
        private boolean active;

        @Override public void close() {
            synchronized (LOCK) {
                if (!active) return;
                active = false;
                if (--senders == 0) {
                    new Handler(Looper.getMainLooper()).post(FileSendService::stopIfIdle);
                }
            }
        }
    }

    static Lease begin(Context context) {
        Lease lease = new Lease();
        Context app = context.getApplicationContext();
        synchronized (LOCK) {
            if (senders == 0) {
                Intent intent = new Intent(app, FileSendService.class);
                try {
                    if (Build.VERSION.SDK_INT >= 26) app.startForegroundService(intent);
                    else app.startService(intent);
                } catch (IllegalStateException | SecurityException denied) {
                    // A background start may be blocked. Keep the user-initiated transfer alive.
                    LimeLog.warning("File send foreground start blocked: " + denied.getClass().getSimpleName());
                    return lease;
                }
            }
            senders++;
            lease.active = true;
        }
        return lease;
    }

    private static void stopIfIdle() {
        synchronized (LOCK) {
            if (current != null && senders == 0) current.stopSelfResult(current.latestStart);
        }
    }

    @Override public int onStartCommand(Intent intent, int flags, int startId) {
        latestStart = startId;
        try {
            if (Build.VERSION.SDK_INT >= 26) {
                NotificationManager manager = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
                manager.createNotificationChannel(new NotificationChannel(CHANNEL,
                        getString(R.string.file_send_channel), NotificationManager.IMPORTANCE_LOW));
            }
            Notification.Builder builder = Build.VERSION.SDK_INT >= 26 ?
                    new Notification.Builder(this, CHANNEL) : new Notification.Builder(this);
            Notification notification = builder.setSmallIcon(android.R.drawable.stat_sys_upload)
                    .setContentTitle("PiuLink").setContentText(getString(R.string.file_send_active))
                    .setOngoing(true).setOnlyAlertOnce(true).build();
            if (Build.VERSION.SDK_INT >= 29)
                startForeground(NOTIFICATION, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE);
            else startForeground(NOTIFICATION, notification);
            synchronized (LOCK) { current = this; }
            // A small transfer can finish before Android delivers onStartCommand.
            stopIfIdle();
        } catch (IllegalStateException | SecurityException denied) {
            LimeLog.warning("Could not promote file send service: " + denied.getClass().getSimpleName());
            stopSelfResult(startId);
        }
        return START_NOT_STICKY;
    }

    @Override public void onDestroy() {
        synchronized (LOCK) {
            if (current == this) current = null;
        }
        stopForeground(true);
        super.onDestroy();
    }

    @Override public IBinder onBind(Intent intent) { return null; }
}
