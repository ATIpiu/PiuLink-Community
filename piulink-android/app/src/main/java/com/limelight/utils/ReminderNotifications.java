package com.limelight.utils;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.view.Gravity;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;
import androidx.core.app.NotificationCompat;
import androidx.core.app.NotificationManagerCompat;
import com.limelight.R;
import java.util.HashMap;
import java.util.Map;
import java.util.concurrent.atomic.AtomicInteger;

/** System notifications for optional notices and ongoing work. All progress handles run on the UI thread. */
public final class ReminderNotifications {
    private static final String CHANNEL = "piulink_reminders";
    private static final String MUTE = "mute";
    private static final String CANCEL = "cancel";
    private static final String ID = "id";
    private static final String TOPIC = "topic";
    private static final long PROGRESS_LIFETIME_MS = 120_000;
    private static final AtomicInteger nextId = new AtomicInteger(new java.security.SecureRandom().nextInt(1 << 29));
    private static final Map<Integer, Progress> ongoing = new HashMap<>();

    private ReminderNotifications() {}

    public static boolean show(Activity activity, int topic, CharSequence title, CharSequence text, boolean help) {
        return ReminderPreferences.shouldShow(activity, topic) &&
                post(activity, topic, topic, title, text, false, false, help);
    }

    public static Progress progress(Activity activity, int topic, CharSequence title, CharSequence text, Runnable cancel) {
        return new Progress(activity, topic, title, text, cancel, false);
    }

    public static Progress connectionProgress(Activity activity, int topic, CharSequence title,
                                              CharSequence text, Runnable cancel) {
        return new Progress(activity, topic, title, text, cancel, true);
    }

    @SuppressLint("MissingPermission")
    private static boolean post(Context context, int id, int topic, CharSequence title, CharSequence text,
                                boolean progress, boolean cancel, boolean help) {
        NotificationManager manager = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        if (manager == null || !NotificationManagerCompat.from(context).areNotificationsEnabled()) return false;
        if (Build.VERSION.SDK_INT >= 33 && context.checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS) !=
                android.content.pm.PackageManager.PERMISSION_GRANTED) return false;
        if (Build.VERSION.SDK_INT >= 26) {
            NotificationChannel channel = new NotificationChannel(CHANNEL,
                    context.getText(R.string.reminder_notification_channel), NotificationManager.IMPORTANCE_LOW);
            channel.setShowBadge(false);
            manager.createNotificationChannel(channel);
            NotificationChannel registered = manager.getNotificationChannel(CHANNEL);
            if (registered == null || registered.getImportance() == NotificationManager.IMPORTANCE_NONE) return false;
        }
        NotificationCompat.Builder notice = new NotificationCompat.Builder(context, CHANNEL)
                .setSmallIcon(R.mipmap.ic_launcher)
                .setContentTitle(title)
                .setContentText(text)
                .setStyle(new NotificationCompat.BigTextStyle().bigText(text))
                .setPriority(NotificationCompat.PRIORITY_LOW)
                .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
                .setLocalOnly(true)
                .setOnlyAlertOnce(true)
                .setShowWhen(false)
                .addAction(0, context.getText(R.string.dialog_dont_show_again), action(context, MUTE, id, topic));
        if (progress) {
            notice.setProgress(0, 0, true).setTimeoutAfter(PROGRESS_LIFETIME_MS);
            if (cancel) notice.addAction(0, context.getText(android.R.string.cancel), action(context, CANCEL, id, topic));
        } else {
            notice.setAutoCancel(true).setTimeoutAfter(10 * 60_000L);
            if (help) {
                Intent troubleshooting = new Intent(context, com.limelight.piulink.BeginnerGuideActivity.class)
                        .putExtra("troubleshooting", true);
                notice.setContentIntent(PendingIntent.getActivity(context, id, troubleshooting,
                        PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE));
            }
        }
        try {
            manager.notify(CHANNEL, id, notice.build());
            return true;
        } catch (SecurityException permissionChanged) {
            return false;
        }
    }

    private static PendingIntent action(Context context, String action, int id, int topic) {
        Intent intent = new Intent(context, Actions.class).setAction(action).putExtra(ID, id).putExtra(TOPIC, topic);
        return PendingIntent.getBroadcast(context, id, intent,
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
    }

    private static void dismissNotification(Context context, int id) {
        NotificationManager manager = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        if (manager != null) manager.cancel(CHANNEL, id);
    }

    public static void openSystemSettings(Activity activity) {
        activity.startActivity(new Intent(android.provider.Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                .putExtra(android.provider.Settings.EXTRA_APP_PACKAGE, activity.getPackageName()));
    }

    public static final class Actions extends BroadcastReceiver {
        @Override public void onReceive(Context context, Intent intent) {
            int id = intent.getIntExtra(ID, 0);
            int topic = intent.getIntExtra(TOPIC, 0);
            if (id == 0 || topic == 0) return;
            if (MUTE.equals(intent.getAction())) {
                ReminderPreferences.suppress(context, topic);
                dismissNotification(context, id);
            } else if (CANCEL.equals(intent.getAction())) {
                Progress progress = ongoing.get(id);
                if (progress != null) progress.cancel();
            }
        }
    }

    public static final class Progress {
        private final Activity owner;
        private final int topic;
        private final int id = nextId.incrementAndGet();
        private final CharSequence title;
        private final Runnable onCancel;
        private final Handler handler = new Handler(Looper.getMainLooper());
        private final Runnable present = this::render;
        private final Runnable expire = this::dismiss;
        private final Runnable tick = this::updateElapsed;
        private final boolean inPage;
        private final long started = android.os.SystemClock.elapsedRealtime();
        private CharSequence text;
        private LinearLayout inline;
        private TextView label;
        private boolean active = true;
        private boolean presented;

        private Progress(Activity activity, int topic, CharSequence title, CharSequence text, Runnable cancel, boolean inPage) {
            owner = activity;
            this.topic = topic;
            this.title = title;
            this.text = text;
            onCancel = cancel;
            this.inPage = inPage;
            handler.postDelayed(present, 400);
            handler.postDelayed(expire, PROGRESS_LIFETIME_MS);
        }

        public void setMessage(CharSequence text) {
            this.text = text;
            if (presented) render();
        }

        public boolean isActive() { return active; }

        private void render() {
            if (!active || owner.isFinishing() || owner.isDestroyed()) return;
            if (inPage && owner.findViewById(R.id.connectionStatusHost) != null) {
                presented = true;
                showInline();
                return;
            }
            if (!ReminderPreferences.shouldShow(owner, topic)) return;
            presented = true;
            if (post(owner, id, topic, title, text, true, onCancel != null, false)) {
                if (onCancel != null) ongoing.put(id, this);
                removeInline();
            } else {
                showInline();
            }
        }

        private void showInline() {
            FrameLayout content = inPage ? owner.findViewById(R.id.connectionStatusHost) : null;
            if (content == null) content = owner.findViewById(android.R.id.content);
            if (content == null) return;
            if (inline != null && inline.getParent() != content) removeInline();
            if (inline == null) {
                inline = new LinearLayout(owner);
                inline.setGravity(Gravity.CENTER_VERTICAL);
                inline.setBackgroundColor(0xff202124);
                inline.setPadding(TouchDialog.dp(owner, 12), 0, 0, 0);
                label = new TextView(owner);
                label.setTextColor(0xffffffff);
                label.setAccessibilityLiveRegion(android.view.View.ACCESSIBILITY_LIVE_REGION_POLITE);
                inline.addView(label, new LinearLayout.LayoutParams(0, -2, 1));
                if (onCancel != null) {
                    Button cancel = new Button(owner);
                    cancel.setText(android.R.string.cancel);
                    cancel.setOnClickListener(v -> cancel());
                    inline.addView(cancel);
                }
                FrameLayout.LayoutParams position = new FrameLayout.LayoutParams(-1, -2, Gravity.TOP);
                content.addView(inline, position);
            }
            updateElapsed();
        }

        private void updateElapsed() {
            handler.removeCallbacks(tick);
            if (label == null) return;
            if (inPage) {
                long seconds = (android.os.SystemClock.elapsedRealtime() - started) / 1000;
                label.setText(seconds == 0 ? text : owner.getString(R.string.connection_progress_elapsed, text, seconds));
                handler.postDelayed(tick, 1_000);
            } else {
                label.setText(text);
            }
        }

        private void removeInline() {
            if (inline == null) return;
            if (inline.getParent() instanceof FrameLayout) ((FrameLayout) inline.getParent()).removeView(inline);
            inline = null;
            label = null;
            handler.removeCallbacks(tick);
        }

        private void cancel() {
            if (!active || onCancel == null) return;
            dismiss();
            onCancel.run();
        }

        public void dismiss() {
            if (!active) return;
            active = false;
            handler.removeCallbacks(present);
            handler.removeCallbacks(expire);
            ongoing.remove(id);
            dismissNotification(owner, id);
            removeInline();
        }
    }
}
