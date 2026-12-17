package com.limelight.utils;

import java.util.ArrayList;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Intent;
import java.util.UUID;
import java.nio.charset.StandardCharsets;
import android.widget.CheckBox;

import com.limelight.R;

public class Dialog implements Runnable {
    private final int topic;
    private final boolean errorNotice;
    private static String noticeKey(String title, String message) {
        return "notice/" + UUID.nameUUIDFromBytes((title + "\n" + message).getBytes(StandardCharsets.UTF_8));
    }

    private final String title;
    private final String message;
    private final Activity activity;
    private final Runnable runOnDismiss;
    private final int actionLabelRes;
    private final Runnable onAction;

    private AlertDialog alert;

    private static final ArrayList<Dialog> rundownDialogs = new ArrayList<>();

    private Dialog(Activity activity, String title, String message, Runnable runOnDismiss, int topic, boolean errorNotice)
    {
        this(activity, title, message, runOnDismiss, topic, errorNotice, 0, null);
    }

    private Dialog(Activity activity, String title, String message, Runnable runOnDismiss, int topic, boolean errorNotice,
                   int actionLabelRes, Runnable onAction)
    {
        this.topic = topic;
        this.errorNotice = errorNotice;
        this.activity = activity;
        this.title = title;
        this.message = message;
        this.runOnDismiss = runOnDismiss;
        this.actionLabelRes = actionLabelRes;
        this.onAction = onAction;
    }

    public static void closeDialogs(Activity owner)
    {
        synchronized (rundownDialogs) {
            java.util.Iterator<Dialog> iterator = rundownDialogs.iterator();
            while (iterator.hasNext()) {
                Dialog dialog = iterator.next();
                if (dialog.activity != owner) continue;
                iterator.remove();
                if (dialog.alert.isShowing()) dialog.alert.dismiss();
            }
        }
    }

    public static void displayDialogWithAction(final Activity activity, int title, String message,
                                               int actionLabelRes, final Runnable onAction, final boolean endAfterDismiss)
    {
        activity.runOnUiThread(new Dialog(activity, activity.getString(title), message, new Runnable() {
            @Override
            public void run() {
                if (endAfterDismiss) {
                    activity.finish();
                }
            }
        }, title, true, actionLabelRes, onAction));
    }

    public static void displayDialog(final Activity activity, int title, String message, final boolean endAfterDismiss)
    {
        activity.runOnUiThread(new Dialog(activity, activity.getString(title), message, new Runnable() {
            @Override
            public void run() {
                if (endAfterDismiss) {
                    activity.finish();
                }
            }
        }, title, true));
    }

    public static void displayDialog(Activity activity, int title, String message, Runnable runOnDismiss)
    {
        activity.runOnUiThread(new Dialog(activity, activity.getString(title), message, runOnDismiss, title, true));
    }

    public static void displayResult(Activity activity, String title, String message) {
        activity.runOnUiThread(new Dialog(activity, title, message, () -> { }, 0, false));
    }

    public static void displayTip(Activity activity, int title, String message) {
        activity.runOnUiThread(new Dialog(activity, activity.getString(title), message, () -> {}, title, false));
    }

    public static void displayTip(Activity activity, int title, int message, Runnable onDismiss) {
        displayTip(activity, title, title, message, onDismiss);
    }

    public static void displayTip(Activity activity, int topic, int title, int message, Runnable onDismiss) {
        activity.runOnUiThread(new Dialog(activity, activity.getString(title), activity.getString(message),
                onDismiss, topic, false));
    }

    @Override
    public void run() {
        if (activity.isFinishing() || activity.isDestroyed()) return;
        if (!errorNotice) {
            if (topic != 0 && !ReminderPreferences.shouldShow(activity, topic)) {
                runOnDismiss.run();
                return;
            }
            if (topic != 0 && ReminderNotifications.show(activity, topic, title, message, false)) {
                runOnDismiss.run();
                return;
            }
        }

        TouchDialog builder = new TouchDialog(activity).setTitle(title);
        builder.setMessage(message);
        CheckBox remember = (topic == 0 || errorNotice) ? null : ReminderPreferences.addCheckbox(activity, builder);
        Runnable acknowledge = () -> {
            synchronized (rundownDialogs) {
                if (!rundownDialogs.remove(this)) return;
            }
            if (remember != null) ReminderPreferences.remember(activity, topic, remember);
            runOnDismiss.run();
        };
        if (actionLabelRes != 0 && onAction != null) {
            builder.setPositiveButton(actionLabelRes, (d, which) -> {
                synchronized (rundownDialogs) {
                    if (!rundownDialogs.remove(this)) return;
                }
                onAction.run();
                runOnDismiss.run();
            });
            builder.setNegativeButton(android.R.string.cancel, (d, which) -> acknowledge.run());
        } else {
            builder.setPositiveButton(android.R.string.ok, (d, which) -> acknowledge.run());
        }
        if (errorNotice) {
            builder.setNeutralButton(R.string.diag_upload, (d, which) -> {
                activity.startActivity(new Intent(activity, com.limelight.preferences.LogActivity.class)
                        .putExtra(com.limelight.preferences.LogActivity.EXTRA_START_UPLOAD, true));
                acknowledge.run();
            });
            if (actionLabelRes == 0 || onAction == null) {
                builder.setNegativeButton(R.string.help, (d, which) -> {
                    acknowledge.run();
                    HelpLauncher.launchTroubleshooting(activity);
                });
            }
        } else if (topic == 0) {
            builder.setNeutralButton(R.string.help, (d, which) -> {
                acknowledge.run();
                HelpLauncher.launchTroubleshooting(activity);
            });
        }
        builder.setOnCancelListener(d -> acknowledge.run());
        alert = builder.create();
        synchronized (rundownDialogs) {
            rundownDialogs.add(this);
            alert.show();
        }
    }

}
