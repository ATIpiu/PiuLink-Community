package com.limelight;

import android.app.AlertDialog;
import android.content.Intent;
import android.os.SystemClock;
import android.view.View;

import com.limelight.computers.DirectInviteTunnel;
import com.limelight.piulink.P2pReconnectPolicy;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.utils.TouchDialog;

/**
 * TV / P2P invite reconnection and replacement stream orchestration
 * extracted from {@link Game}.
 */
final class GameReconnectController {
    private final Game game;

    GameReconnectController(Game game) {
        this.game = game;
    }

    void showTvReconnect(boolean automatic, int retryMessage, int reconnectAttempt) {
        if (game.leavingStream || game.streamPageStopped || game.isFinishing() || game.isDestroyed()) return;
        AlertDialog dialog = new TouchDialog(game)
                .setTitle(R.string.tv_connection_lost)
                .setMessage(game.getString(R.string.tv_reconnect_host, game.getIntent().getStringExtra(Game.EXTRA_PC_NAME)))
                .setNegativeButton(R.string.tv_return_to_library, (d, which) -> cancelTvReconnect())
                .setPositiveButton(R.string.screen_retry_connection, null)
                .setOnCancelListener(d -> cancelTvReconnect()).create();
        game.tvReconnectDialog = dialog;
        boolean shown = com.limelight.utils.ReminderPreferences.showProgress(game, dialog,
                game.getText(R.string.tv_connection_lost), R.string.tv_connection_lost);
        if (shown) {
            wireTvRetryButton(dialog, false);
        }
        game.stopConnection(() -> {
            if (game.tvReconnectDialog != dialog || game.isFinishing() || game.isDestroyed()) return;
            if (automatic) {
                long started = SystemClock.elapsedRealtime();
                long delayMs = P2pReconnectPolicy.retryDelayMs(reconnectAttempt);
                game.reconnectHandler.postDelayed(
                        () -> waitForTvNetwork(dialog, started, reconnectAttempt + 1), delayMs);
            } else {
                offerTvRetry(dialog, retryMessage);
            }
        });
    }

    void waitForTvNetwork(AlertDialog dialog, long started, int nextAttempt) {
        if (game.tvReconnectDialog != dialog || game.leavingStream || game.streamPageStopped || game.isFinishing() || game.isDestroyed()) return;
        android.net.ConnectivityManager network = game.getSystemService(android.net.ConnectivityManager.class);
        boolean online = network != null && network.getActiveNetwork() != null;
        switch (P2pReconnectPolicy.tvNetworkStep(online, SystemClock.elapsedRealtime() - started)) {
            case CONNECT:
                dismissTvReconnect();
                prepareReplacementStream(nextAttempt);
                break;
            case WAIT:
                dialog.setMessage(game.getString(R.string.tv_network_wait));
                game.reconnectHandler.postDelayed(() -> waitForTvNetwork(dialog, started, nextAttempt), 500);
                break;
            case OFFER_RETRY:
                offerTvRetry(dialog, R.string.tv_network_timeout);
                break;
        }
    }

    void wireTvRetryButton(AlertDialog dialog, boolean visible) {
        View retry = dialog.getButton(AlertDialog.BUTTON_POSITIVE);
        View negative = dialog.getButton(AlertDialog.BUTTON_NEGATIVE);
        if (retry != null) {
            retry.setVisibility(visible ? View.VISIBLE : View.GONE);
            retry.setOnClickListener(v -> {
                retry.setVisibility(View.GONE);
                if (negative != null) {
                    negative.requestFocus();
                }
                if (!com.limelight.utils.ReminderPreferences.shouldShow(game, R.string.tv_connection_lost)) {
                    dialog.hide();
                }
                waitForTvNetwork(dialog, SystemClock.elapsedRealtime(), 1);
            });
            if (visible) {
                retry.requestFocus();
            } else if (negative != null) {
                negative.requestFocus();
            }
        } else if (negative != null) {
            negative.requestFocus();
        }
    }

    void offerTvRetry(AlertDialog dialog, int message) {
        if (game.leavingStream || game.streamPageStopped || game.isFinishing() || game.isDestroyed() || game.tvReconnectDialog != dialog) {
            return;
        }
        if (!dialog.isShowing()) {
            dialog.show();
        }
        dialog.setMessage(game.getString(message));
        wireTvRetryButton(dialog, true);
    }

    void dismissTvReconnect() {
        if (game.tvReconnectDialog != null) {
            game.tvReconnectDialog.dismiss();
            game.tvReconnectDialog = null;
        }
    }

    void cancelTvReconnect() {
        game.leavingStream = true;
        game.reconnectHandler.removeCallbacksAndMessages(null);
        dismissTvReconnect();
        game.finish();
    }

    void prepareReplacementStream(int attempt) {
        if (game.leavingStream || game.streamPageStopped || game.isFinishing() || game.isDestroyed()) return;
        if (game.inviteRecovery == null) {
            prepareReplacementDisplay(attempt);
        } else {
            recoverInviteStream(attempt, SystemClock.elapsedRealtime());
        }
    }

    void recoverInviteStream(int attempt, long started) {
        if (game.leavingStream || game.streamPageStopped || game.isFinishing() || game.isDestroyed() || game.inviteRecoveryWorker != null) return;
        boolean online = DirectInviteTunnel.recoveryNetworkReady(game);
        switch (P2pReconnectPolicy.tvNetworkStep(online, SystemClock.elapsedRealtime() - started)) {
            case WAIT:
                game.reconnectHandler.postDelayed(() -> recoverInviteStream(attempt, started), 500);
                return;
            case OFFER_RETRY:
                offerInviteRecoveryRetry(attempt);
                return;
            case CONNECT:
                break;
        }
        game.inviteRecoveryWorker = new Thread(() -> {
            final Thread worker = Thread.currentThread();
            boolean ready = false;
            try {
                game.inviteRecovery.reconnect(game.getApplicationContext(), game.serverCert);
                ready = true;
            } catch (InterruptedException cancelled) {
                worker.interrupt();
            } catch (java.io.IOException failure) {
                LimeLog.warning("PiuLink stream tunnel recovery failed: " + failure.getClass().getSimpleName());
            }
            final boolean recovered = ready;
            game.runOnUiThread(() -> {
                if (game.inviteRecoveryWorker != worker) return;
                game.inviteRecoveryWorker = null;
                if (worker.isInterrupted() || game.leavingStream || game.streamPageStopped || game.isFinishing() || game.isDestroyed()) return;
                if (recovered) prepareReplacementDisplay(attempt);
                else offerInviteRecoveryRetry(attempt);
            });
        }, "PiuLink stream tunnel recovery");
        game.inviteRecoveryWorker.start();
    }

    void offerInviteRecoveryRetry(int attempt) {
        new TouchDialog(game)
                .setTitle(R.string.conn_terminated_title)
                .setMessage(R.string.p2p_recovery_failed)
                .setNeutralButton(R.string.diag_upload, (dialog, which) -> {
                    game.startActivity(new Intent(game, com.limelight.preferences.LogActivity.class));
                    cancelTvReconnect();
                })
                .setNegativeButton(android.R.string.cancel, (dialog, which) -> cancelTvReconnect())
                .setPositiveButton(R.string.screen_retry_connection, (dialog, which) -> prepareReplacementStream(attempt))
                .setOnCancelListener(dialog -> cancelTvReconnect())
                .show();
    }

    void prepareReplacementDisplay(int attempt) {
        com.limelight.piulink.MonitorSelection.connectDefault(game, game.getIntent().getStringExtra(Game.EXTRA_PC_UUID),
                game.getIntent().getStringExtra(Game.EXTRA_HOST), game.getIntent().getBooleanExtra(Game.EXTRA_SUPER_SCREEN, false),
                (index, w, h, fps, id) -> replacePreparedStream(attempt, w, h, fps, id));
    }

    void replacePreparedStream(int attempt, int width, int height, int fps, String requestId) {
        replacePreparedStream(attempt, width, height, fps, requestId, game.getIntent().getBooleanExtra(Game.EXTRA_SUPER_SCREEN, false));
    }

    void replacePreparedStream(int attempt, int width, int height, int fps, String requestId, boolean superScreen) {
        if (game.leavingStream || game.streamPageStopped || game.isFinishing() || game.isDestroyed()) {
            com.limelight.piulink.MonitorSelection.release(game,
                    game.getIntent().getStringExtra(Game.EXTRA_PC_UUID),
                    game.getIntent().getStringExtra(Game.EXTRA_HOST), requestId);
            return;
        }
        if (attempt > 0 && !superScreen) {
            PreferenceConfiguration currentPrefs = PreferenceConfiguration.readPreferences(
                    game, game.getIntent().getStringExtra(Game.EXTRA_PC_UUID));
            if ((currentPrefs.width != game.initialPrefWidth ||
                    currentPrefs.height != game.initialPrefHeight ||
                    currentPrefs.fps != game.initialPrefFps) &&
                    currentPrefs.width > 0 && currentPrefs.height > 0) {
                width = currentPrefs.width;
                height = currentPrefs.height;
                if (currentPrefs.fps > 0) {
                    fps = currentPrefs.fps;
                }
            }
        }
        Intent replacement = new Intent(game.getIntent()).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        replacement.putExtra(Game.EXTRA_SUPER_SCREEN, superScreen);
        replacement.putExtra(Game.EXTRA_STREAM_WIDTH, width);
        replacement.putExtra(Game.EXTRA_STREAM_HEIGHT, height);
        replacement.putExtra(Game.EXTRA_STREAM_FPS, fps);
        replacement.putExtra(Game.EXTRA_DISPLAY_PREPARATION, requestId);
        replacement.putExtra(Game.EXTRA_P2P_RECONNECT_ATTEMPT, attempt);
        game.replacementStreamIntent = replacement;
        game.finish();
    }
}
