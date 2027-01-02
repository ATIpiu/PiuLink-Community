package com.limelight.piulink;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.ServiceInfo;
import android.media.AudioManager;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.Game;
import com.limelight.binding.audio.AndroidAudioRenderer;

public final class BackgroundStreamService extends Service {
    public static final String ACTION_STOP = "labs.atipiu.piulink.STOP_BACKGROUND_STREAM";
    public static final String ACTION_FOREGROUND_DENIED = "labs.atipiu.piulink.BACKGROUND_STREAM_FOREGROUND_DENIED";
    public static final String EXTRA_SESSION = "backgroundSession";
    public static final String EXTRA_TIMEOUT_MINUTES = "timeoutMinutes";
    private static final int MIN_TIMEOUT_MINUTES = 1;
    private static final int MAX_TIMEOUT_MINUTES = 1440;
    private static final String CHANNEL_ID = "piulink_background_stream";
    private static final int NOTIFICATION_ID = 48014; // 48012 belongs to FileReceiveService.
    private final Handler handler = new Handler(Looper.getMainLooper());
    private Runnable timeout;
    private String activeSession;
    private boolean noisyReceiverRegistered;
    private final BroadcastReceiver becomingNoisyReceiver = new BroadcastReceiver() {
        @Override
        public void onReceive(Context context, Intent intent) {
            if (AudioManager.ACTION_AUDIO_BECOMING_NOISY.equals(intent.getAction())) {
                LimeLog.info("BackgroundStreamService: audio becoming noisy (output disconnected); muting stream audio");
                AndroidAudioRenderer.setNoisyMuted(true);
                handler.post(() -> android.widget.Toast.makeText(
                        getApplicationContext(),
                        R.string.audio_noisy_muted_toast,
                        android.widget.Toast.LENGTH_LONG).show());
            }
        }
    };

    @Override public void onCreate() {
        super.onCreate();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            NotificationChannel channel = new NotificationChannel(CHANNEL_ID,
                    getString(R.string.background_stream_channel), NotificationManager.IMPORTANCE_LOW);
            channel.setDescription(getString(R.string.background_stream_channel_summary));
            getSystemService(NotificationManager.class).createNotificationChannel(channel);
        }
        if (!noisyReceiverRegistered) {
            IntentFilter filter = new IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY);
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                registerReceiver(becomingNoisyReceiver, filter, Context.RECEIVER_NOT_EXPORTED);
            } else {
                registerReceiver(becomingNoisyReceiver, filter);
            }
            noisyReceiverRegistered = true;
        }
    }

    @Override public int onStartCommand(Intent intent, int flags, int startId) {
        String session = intent == null ? null : intent.getStringExtra(EXTRA_SESSION);
        if (session == null) { stopSelfResult(startId); return START_NOT_STICKY; }
        activeSession = session;
        int rawMinutes = intent.getIntExtra(EXTRA_TIMEOUT_MINUTES, 15);
        int minutes = rawMinutes <= 0 ? 0 : Math.max(MIN_TIMEOUT_MINUTES, Math.min(MAX_TIMEOUT_MINUTES, rawMinutes));
        Intent stop = new Intent(this, BackgroundStreamActionReceiver.class).setAction(ACTION_STOP)
                .setData(new android.net.Uri.Builder().scheme("piulink").authority("background").appendPath(session).build())
                .putExtra(EXTRA_SESSION, session);
        PendingIntent stopAction = PendingIntent.getBroadcast(this, 0, stop,
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        Intent resume = new Intent(this, Game.class)
                .addFlags(Intent.FLAG_ACTIVITY_REORDER_TO_FRONT | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        PendingIntent resumeAction = PendingIntent.getActivity(this, 1, resume,
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        Notification.Builder builder = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O
                ? new Notification.Builder(this, CHANNEL_ID) : new Notification.Builder(this);
        builder.setSmallIcon(R.mipmap.ic_launcher)
                .setContentTitle(getString(R.string.background_stream_active))
                .setContentText(minutes <= 0
                        ? getString(R.string.background_stream_no_timeout)
                        : getString(R.string.background_stream_timeout, minutes))
                .setOngoing(true)
                .setCategory(Notification.CATEGORY_SERVICE)
                .setContentIntent(resumeAction)
                .addAction(0, getString(R.string.stream_disconnect), stopAction);
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                startForeground(NOTIFICATION_ID, builder.build(), ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK);
            } else {
                startForeground(NOTIFICATION_ID, builder.build());
            }
        } catch (IllegalStateException | SecurityException unavailable) {
            LimeLog.warning("Could not promote the background stream service to foreground: " + unavailable.getClass().getSimpleName());
            Intent denied = new Intent(this, BackgroundStreamActionReceiver.class)
                    .setAction(ACTION_FOREGROUND_DENIED)
                    .putExtra(EXTRA_SESSION, session);
            sendBroadcast(denied);
            handler.post(() -> android.widget.Toast.makeText(
                    getApplicationContext(),
                    R.string.background_stream_fg_denied,
                    android.widget.Toast.LENGTH_LONG).show());
            stopSelfResult(startId);
            return START_NOT_STICKY;
        }
        if (timeout != null) handler.removeCallbacks(timeout);
        timeout = () -> {
            sendBroadcast(stop);
            stopSelfResult(startId);
        };
        if (minutes > 0) handler.postDelayed(timeout, minutes * 60_000L);
        return START_NOT_STICKY;
    }

    @Override public void onTaskRemoved(Intent rootIntent) {
        if (activeSession != null) {
            Intent stop = new Intent(this, BackgroundStreamActionReceiver.class).setAction(ACTION_STOP)
                    .setData(new android.net.Uri.Builder().scheme("piulink").authority("background").appendPath(activeSession).build())
                    .putExtra(EXTRA_SESSION, activeSession);
            sendBroadcast(stop);
            activeSession = null;
        }
        stopSelf();
        super.onTaskRemoved(rootIntent);
    }

    @Override public void onDestroy() {
        activeSession = null;
        if (timeout != null) handler.removeCallbacks(timeout);
        if (noisyReceiverRegistered) {
            try {
                unregisterReceiver(becomingNoisyReceiver);
            } catch (IllegalArgumentException ignored) { }
            noisyReceiverRegistered = false;
        }
        super.onDestroy();
    }

    @Override public IBinder onBind(Intent intent) { return null; }
}
