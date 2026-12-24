package com.limelight.piulink.host;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.util.Log;

/**
 * Bidirectional clipboard synchronization bridge for Android Host mode with loopback suppression.
 */
public final class HostClipboardBridge {
    private static final String TAG = "HostClipboardBridge";
    private static final long LOOPBACK_SUPPRESSION_MS = 2_000L;

    public interface ClipboardListener {
        void onLocalClipboardChanged(String text);
    }

    public interface Listener extends ClipboardListener {
    }

    private final Context appContext;
    private final ClipboardManager clipboardManager;
    private final ClipboardListener listener;
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final Object lock = new Object();

    private boolean started = false;
    private String lastRemoteText = null;
    private long lastRemoteAppliedAtMs = 0L;
    private String lastLocalEmittedText = null;

    private final ClipboardManager.OnPrimaryClipChangedListener systemListener =
            this::handlePrimaryClipChanged;

    public HostClipboardBridge(Context context, ClipboardListener listener) {
        this.appContext = context != null ? context.getApplicationContext() : null;
        this.clipboardManager = appContext != null
                ? (ClipboardManager) appContext.getSystemService(Context.CLIPBOARD_SERVICE)
                : null;
        this.listener = listener;
    }

    public void start() {
        if (clipboardManager == null) {
            Log.w(TAG, "ClipboardManager unavailable");
            return;
        }
        synchronized (lock) {
            if (started) {
                return;
            }
            started = true;
        }
        runOnMainThread(() -> {
            try {
                clipboardManager.addPrimaryClipChangedListener(systemListener);
            } catch (Throwable t) {
                Log.w(TAG, "Failed to register clipboard listener", t);
            }
        });
    }

    public void stop() {
        if (clipboardManager == null) {
            return;
        }
        synchronized (lock) {
            if (!started) {
                return;
            }
            started = false;
        }
        runOnMainThread(() -> {
            try {
                clipboardManager.removePrimaryClipChangedListener(systemListener);
            } catch (Throwable t) {
                Log.w(TAG, "Failed to unregister clipboard listener", t);
            }
        });
    }

    /**
     * Writes remote clipboard text to the Android system clipboard while recording it to suppress
     * echo loopback when Android fires {@code onPrimaryClipChanged}.
     */
    public void applyRemoteClipboard(String text) {
        if (clipboardManager == null || text == null) {
            return;
        }
        synchronized (lock) {
            lastRemoteText = text;
            lastRemoteAppliedAtMs = SystemClock.elapsedRealtime();
            lastLocalEmittedText = text;
        }
        runOnMainThread(() -> {
            try {
                ClipData clip = ClipData.newPlainText("PiuLink", text);
                clipboardManager.setPrimaryClip(clip);
            } catch (Throwable t) {
                Log.w(TAG, "Failed to apply remote clipboard text", t);
            }
        });
    }

    private void handlePrimaryClipChanged() {
        if (clipboardManager == null || appContext == null) {
            return;
        }
        String text;
        try {
            if (!clipboardManager.hasPrimaryClip()) {
                return;
            }
            ClipData clip = clipboardManager.getPrimaryClip();
            if (clip == null || clip.getItemCount() <= 0) {
                return;
            }
            CharSequence coerced = clip.getItemAt(0).coerceToText(appContext);
            if (coerced == null) {
                return;
            }
            text = coerced.toString();
        } catch (Throwable t) {
            Log.w(TAG, "Failed to read system clipboard", t);
            return;
        }

        if (text.isEmpty()) {
            return;
        }

        synchronized (lock) {
            if (!started) {
                return;
            }
            long now = SystemClock.elapsedRealtime();
            if (text.equals(lastRemoteText) && (now - lastRemoteAppliedAtMs) < LOOPBACK_SUPPRESSION_MS) {
                return;
            }
            if (text.equals(lastLocalEmittedText)) {
                return;
            }
            lastLocalEmittedText = text;
        }

        if (listener != null) {
            try {
                listener.onLocalClipboardChanged(text);
            } catch (Throwable t) {
                Log.w(TAG, "ClipboardListener threw exception", t);
            }
        }
    }

    private void runOnMainThread(Runnable action) {
        if (Looper.myLooper() == Looper.getMainLooper()) {
            action.run();
        } else {
            mainHandler.post(action);
        }
    }
}
