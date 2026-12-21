package com.limelight;

import com.limelight.nvstream.NvConnection;

/**
 * Local/host cursor hiding handshake and cursor shape polling extracted from {@link Game}.
 */
final class GameLocalCursorController {
    private final Game game;

    GameLocalCursorController(Game game) {
        this.game = game;
    }

    void updateLocalCursor(boolean enabled) {
        int generation = ++game.cursorUpdateGeneration;
        game.cursorHandler.removeCallbacksAndMessages(null);
        game.touchCursorAck = false;
        game.hideTouchPointer();
        game.updatePointerTracking();
        game.cursorVisible = false;
        game.applyHostCursorShape(0);
        game.inputCaptureProvider.hideCursor();
        if (!game.connected || game.conn == null || !game.conn.supportsPiuLinkControl()) return;
        if (game.conn.setHostCursorHidden(enabled)) requestCursorMode(game.conn, enabled, generation, 0);
    }

    void requestCursorMode(NvConnection session, boolean enabled, int generation, int poll) {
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
        if (ack == 0 || poll >= 24) {
            DiagnosticReport.playbackEvent("stream.android.cursor_mode",
                    "PiuLink local cursor did not receive confirmation", 0);
            if (enabled) session.setHostCursorHidden(false);
            return;
        }
        game.cursorHandler.postDelayed(() -> requestCursorMode(session, enabled, generation, poll + 1), 100);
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
        game.touchCursorAck = false;
        game.hideTouchPointer();
        game.updatePointerTracking();
        game.cursorVisible = false;
        if (game.conn != null) game.conn.setHostCursorHidden(false);
    }
}
