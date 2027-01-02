package com.limelight;

import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.preference.PreferenceManager;
import android.view.View;

import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.piulink.PiuLinkRustBridge;

/**
 * 3-mode performance HUD controller (off / simple / detailed), 1-second Rust
 * telemetry refresh ticker, and auto detailed stream logging extracted from {@link Game}.
 */
final class GameHudController {
    private final Game game;
    private final Handler refreshHandler = new Handler(Looper.getMainLooper());
    private boolean tickerRunning;
    private long lastLogMs;
    private final Runnable ticker = new Runnable() {
        @Override
        public void run() {
            if (!tickerRunning || game.isFinishing() || game.isDestroyed() || game.hudMode == Game.HUD_MODE_OFF) {
                tickerRunning = false;
                return;
            }
            refreshRustHudNow(true);
            refreshHandler.postDelayed(this, 1000L);
        }
    };

    GameHudController(Game game) {
        this.game = game;
    }

    static String modeKey(int mode) {
        return HudPreferences.modeKey(mode);
    }

    static String modeLabel(int mode) {
        if (mode == Game.HUD_MODE_DETAILED) return "高级（自动记录日志）";
        if (mode == Game.HUD_MODE_SIMPLE) return "简单";
        return "已关闭";
    }

    void cycleMode() {
        setMode((game.hudMode + 1) % 3);
    }

    void setEnabled(boolean enabled) {
        setMode(enabled ? Game.HUD_MODE_SIMPLE : Game.HUD_MODE_OFF);
    }

    void setMode(int newMode) {
        int prevMode = game.hudMode;
        game.hudMode = newMode;
        boolean visible = game.hudMode != Game.HUD_MODE_OFF;
        game.prefConfig.enablePerfOverlay = visible;
        HudPreferences.setMode(PreferenceManager.getDefaultSharedPreferences(game), game.hudMode);
        if (!visible) {
            game.performanceOverlayView.setVisibility(View.GONE);
        }
        if (prevMode != Game.HUD_MODE_DETAILED && game.hudMode == Game.HUD_MODE_DETAILED) {
            LimeLog.infoEvent("stream.hud.detailed_log_started", "stream-hud",
                    "高级 HUD 已开启，自动开始记录串流详细日志", null, null);
        } else if (prevMode == Game.HUD_MODE_DETAILED && game.hudMode != Game.HUD_MODE_DETAILED) {
            LimeLog.infoEvent("stream.hud.detailed_log_stopped", "stream-hud",
                    "高级 HUD 已关闭，停止记录串流详细日志", null, null);
        }
        if (visible) {
            if (!PiuLinkRustBridge.nativeIsNdkVideoActive() && game.lastJavaHud != null) {
                game.onPerfUpdate(game.lastJavaHud);
            } else {
                refreshRustHudNow(false);
            }
            startTicker();
            if (game.performanceOverlayView.hasRows() && !game.isHidingOverlays && !game.streamMenuOpen) {
                game.performanceOverlayView.setVisibility(View.VISIBLE);
                game.updatePerformanceOverlayGeometry();
            }
        } else {
            stopTicker();
        }
        game.updateStreamMenuSettingStates();
        game.refreshRightDock();
        game.showStreamToast("性能浮层 · " + modeLabel(game.hudMode));
    }

    void startTicker() {
        if (tickerRunning) return;
        tickerRunning = true;
        refreshHandler.removeCallbacks(ticker);
        refreshHandler.postDelayed(ticker, 1000L);
    }

    void stopTicker() {
        tickerRunning = false;
        refreshHandler.removeCallbacks(ticker);
    }

    void refreshRustHudNow(boolean allowLog) {
        if (game.performanceOverlayView == null || game.hudMode == Game.HUD_MODE_OFF) return;
        long now = SystemClock.elapsedRealtime();
        boolean sample = allowLog && game.hudMode == Game.HUD_MODE_DETAILED && game.connected
                && !game.streamPageStopped && (lastLogMs == 0 || now - lastLogMs >= 10000);
        if (!PiuLinkRustBridge.nativeIsNdkVideoActive()) {
            // Java renderer owns structured rows and drains input counters once.
            if (sample && game.lastJavaHud != null && !game.lastJavaHud.metrics.isEmpty()) {
                LimeLog.infoEvent("stream.hud.detailed_stats", "stream-hud", game.lastJavaHud.metrics, null, null);
                lastLogMs = now;
            }
            return;
        }
        long packedRtt = MoonBridge.getEstimatedRttInfo();
        int rttMs = packedRtt >= 0 ? (int) (packedRtt >> 32) : 0;
        int rttVarMs = packedRtt >= 0 ? (int) (packedRtt & 0xffffffffL) : 0;
        int targetKbps = game.conn != null && game.conn.supportsPiuLinkControl() && game.conn.getAppliedLiveBitrate() > 0
                ? game.conn.getAppliedLiveBitrate() : game.prefConfig.bitrate;
        String route = game.inviteRouteStatus != null ? game.inviteRouteStatus.trim() : "";
        String extra = "";
        if (game.hudMode == Game.HUD_MODE_DETAILED) {
            String mouseStats = game.mouseInputStats.takeSummary(SystemClock.uptimeMillis());
            String touchStats = game.touchInputStats.takeSummary(SystemClock.uptimeMillis())
                    .replace("Mouse input:", "Touch input:");
            StringBuilder sb = new StringBuilder();
            if (!mouseStats.isEmpty()) sb.append(mouseStats);
            if (!touchStats.isEmpty()) {
                if (sb.length() > 0) sb.append('\n');
                sb.append(touchStats);
            }
            extra = sb.toString();
        }
        String formatted = PiuLinkRustBridge.nativeFormatHud(
                modeKey(game.hudMode), rttMs, rttVarMs, targetKbps, route, extra);
        if (formatted != null && !formatted.isEmpty()) {
            game.performanceOverlayView.setText(formatted);
            if (!game.isHidingOverlays && !game.streamMenuOpen && game.performanceOverlayView.hasRows()) {
                game.performanceOverlayView.setVisibility(View.VISIBLE);
                game.updatePerformanceOverlayGeometry();
            }
        }
        if (sample) {
            lastLogMs = now;
            String logLine = PiuLinkRustBridge.nativeFormatHudLogLine(
                    rttMs, rttVarMs, targetKbps, route);
            if (logLine != null && !logLine.isEmpty()) {
                LimeLog.infoEvent("stream.hud.detailed_stats", "stream-hud", logLine, null, null);
            }
        }
    }
}
