package com.limelight.computers;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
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

import java.util.concurrent.atomic.AtomicBoolean;

/** Keeps already verified peer connections available while the app has no visible Activity. */
public final class P2pKeepAliveService extends Service {
    private static final String CHANNEL = "piulink_p2p";
    private static final String DISCONNECT = "com.limelight.action.DISCONNECT_P2P";
    private static final int NOTIFICATION_ID = 48015;
    private static final long CHECK_PERIOD_MS = 5_000;
    private static final AtomicBoolean requested = new AtomicBoolean();

    private final Handler main = new Handler(Looper.getMainLooper());
    private final Runnable checkRoutes = this::checkRoutes;

    public static void ensureRunning(Context context) {
        if (!DirectInviteTunnel.hasRetainedPaths() || !requested.compareAndSet(false, true)) return;
        try {
            context.getApplicationContext().startForegroundService(new Intent(context, P2pKeepAliveService.class));
        } catch (IllegalStateException | SecurityException unavailable) {
            requested.set(false);
            LimeLog.warning("Could not start the P2P foreground service: " + unavailable.getClass().getSimpleName());
        }
    }

    @Override public void onCreate() {
        super.onCreate();
        getSystemService(NotificationManager.class).createNotificationChannel(new NotificationChannel(
                CHANNEL, getString(R.string.p2p_keepalive_channel), NotificationManager.IMPORTANCE_LOW));
    }

    @Override public int onStartCommand(Intent intent, int flags, int startId) {
        PendingIntent stop = PendingIntent.getService(this, 0,
                new Intent(this, P2pKeepAliveService.class).setAction(DISCONNECT),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        Notification.Builder notification = new Notification.Builder(this, CHANNEL)
                .setSmallIcon(R.mipmap.ic_launcher)
                .setContentTitle(getString(R.string.p2p_keepalive_active))
                .setContentText(getString(R.string.p2p_keepalive_detail))
                .setOngoing(true)
                .setOnlyAlertOnce(true)
                .addAction(0, getString(R.string.p2p_keepalive_disconnect), stop);
        Intent open = getPackageManager().getLaunchIntentForPackage(getPackageName());
        if (open != null) notification.setContentIntent(PendingIntent.getActivity(this, 0, open,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT));
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(NOTIFICATION_ID, notification.build(), ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE);
        } else {
            startForeground(NOTIFICATION_ID, notification.build());
        }
        if (intent != null && DISCONNECT.equals(intent.getAction())) {
            new Thread(DirectInviteTunnel::disconnectRetainedPaths, "PiuLink disconnect peers").start();
        }
        main.removeCallbacks(checkRoutes);
        checkRoutes();
        return START_NOT_STICKY;
    }

    private void checkRoutes() {
        if (DirectInviteTunnel.hasRetainedPaths()) {
            main.postDelayed(checkRoutes, CHECK_PERIOD_MS);
        } else {
            requested.set(false);
            if (DirectInviteTunnel.hasRetainedPaths()) ensureRunning(this);
            else stopSelf();
        }
    }

    @Override public void onDestroy() {
        main.removeCallbacks(checkRoutes);
        requested.set(false);
        super.onDestroy();
    }

    @Override public IBinder onBind(Intent intent) { return null; }
}
