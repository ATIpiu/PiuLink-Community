package com.limelight;

import com.limelight.nvstream.NvConnection;

/**
 * Local/host cursor hiding handshake and cursor shape polling extracted from {@link Game}.
 */
final class GameLocalCursorController {
    // Worst case without confirmation: three handshakes, each with up to 9 sends spaced 100 ms
    // apart or 2 s of polling, plus two short backoffs — under 10 seconds before host-cursor fallback.
    private static final int CURSOR_SEND_MAX_RETRIES = 8;
    private static final int CURSOR_HANDSHAKE_MAX_RETRIES = 2;
    private static final int CURSOR_POLL_MAX_RETRIES = 20;

    private final Game game;

    GameLocalCursorController(Game game) {
        this.game = game;
    }

    void updateLocalCursor(boolean enabled) {
        int generation = ++game.cursorUpdateGeneration;
        game.cursorHandler.removeCallbacksAndMessages(null);
        game.resetScrollCursorState();
        game.touchCursorAck = false;
        game.hideTouchPointer();
        game.updatePointerTracking();
        game.cursorVisible = false;
        game.applyHostCursorShape(0);
        game.refreshTouchCursorImage();
        game.inputCaptureProvider.hideCursor();
        if (!game.connected || game.conn == null || !game.conn.supportsPiuLinkControl()) return;
        sendHostCursorMode(game.conn, enabled, generation, 0, 0);
    }

    private void sendHostCursorMode(NvConnection session, boolean enabled, int generation, int attempt, int handshakeAttempt) {
        if (generation != game.cursorUpdateGeneration || !game.connected || session != game.conn) return;
        if (session.setHostCursorHidden(enabled)) {
            requestCursorMode(session, enabled, generation, 0, handshakeAttempt);
        } else if (attempt < CURSOR_SEND_MAX_RETRIES) {
            game.cursorHandler.postDelayed(
                    () -> sendHostCursorMode(session, enabled, generation, attempt + 1, handshakeAttempt), 100);
        } else {
            DiagnosticReport.playbackEvent("stream.android.cursor_mode",
                    "PiuLink local cursor send retries exhausted", enabled ? 1 : 2);
            onCursorModeFailed(session, enabled);
        }
    }

    void requestCursorMode(NvConnection session, boolean enabled, int generation, int poll, int handshakeAttempt) {
        if (generation != game.cursorUpdateGeneration || !game.connected || session != game.conn) return;
        int ack = session.getHostCursorMode();
        if (ack == (enabled ? 1 : 2)) {
            game.cursorVisible = enabled;
            DiagnosticReport.playbackEvent("stream.android.cursor_mode",
                    "PiuLink local cursor " + (enabled ? "enabled" : "disabled"), ack);
            if (enabled) {
                game.touchCursorAck = game.prefConfig.touchscreenTrackpad;
                game.touchCursorActive = game.touchCursorAck;
                if (game.touchCursorActive) game.updatePointerTracking();
                else game.inputCaptureProvider.showCursor();
                game.applyHostCursorShape(session.getHostCursorShape());
                game.cursorHandler.postDelayed(() -> monitorHostCursor(session, generation), 50);
            }
            return;
        }
        if (ack == 0 || poll >= CURSOR_POLL_MAX_RETRIES) {
            if (handshakeAttempt < CURSOR_HANDSHAKE_MAX_RETRIES) {
                // The previous stream session or native control channel may still be settling;
                // retry instead of silently leaving the saved local-cursor setting disabled.
                long delay = ack == 0 ? 500 : 150;
                game.cursorHandler.postDelayed(
                        () -> sendHostCursorMode(session, enabled, generation, 0, handshakeAttempt + 1), delay);
                return;
            }
            DiagnosticReport.playbackEvent("stream.android.cursor_mode",
                    "PiuLink local cursor did not receive confirmation after retries", ack);
            onCursorModeFailed(session, enabled);
            return;
        }
        game.cursorHandler.postDelayed(
                () -> requestCursorMode(session, enabled, generation, poll + 1, handshakeAttempt), 100);
    }

    private void onCursorModeFailed(NvConnection session, boolean enabled) {
        if (enabled && session != null) {
            session.setHostCursorHidden(false);
        }
        game.touchCursorAck = false;
        game.touchCursorActive = false;
        game.hideTouchPointer();
        game.updatePointerTracking();
        game.cursorVisible = false;
        game.applyHostCursorShape(0);
        game.inputCaptureProvider.hideCursor();
    }

    void monitorHostCursor(NvConnection session, int generation) {
        if (generation != game.cursorUpdateGeneration || !game.connected || session != game.conn) return;
        if (session.getHostCursorMode() != 1) {
            DiagnosticReport.playbackEvent("stream.android.cursor_mode",
                    "PiuLink local cursor released by Host", 2);
            game.touchCursorAck = false;
            game.hideTouchPointer();
            game.updatePointerTracking();
            game.cursorVisible = false;
            game.applyHostCursorShape(0);
            game.inputCaptureProvider.hideCursor();
            return;
        }
        game.applyHostCursorShape(session.getHostCursorShape());
        game.cursorHandler.postDelayed(() -> monitorHostCursor(session, generation), 50);
    }

    void restoreHostCursorCapture() {
        ++game.cursorUpdateGeneration;
        game.cursorHandler.removeCallbacksAndMessages(null);
        game.resetScrollCursorState();
        game.touchCursorAck = false;
        game.hideTouchPointer();
        game.updatePointerTracking();
        game.cursorVisible = false;
        if (game.conn != null) game.conn.setHostCursorHidden(false);
    }
}
