package com.limelight.piulink;

import android.content.Context;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/** Input routing and demand hints scoped to one foreground stream. All UI state is owned by the main thread. */
public final class SessionInputHints {
    public interface Listener {
        boolean canShowKeyboard();
        void showKeyboard();
        void microphoneUse(boolean active, Boolean supported, boolean checked);
        void viewportPosition(float x, float y, boolean caret, long requestedAt);
    }
    private final Context context;
    private final String host, session, hostId, requestedMicrophoneBackend;
    private final Listener listener;
    private final java.security.cert.X509Certificate certificate;
    private com.limelight.nvstream.http.NvHTTP paired;
    private final Handler ui = new Handler(Looper.getMainLooper());
    private final ExecutorService worker = Executors.newSingleThreadExecutor();
    private int click, generation;
    private boolean running, textUnsupported, microphonePollUnsupported, checkingText;
    private long clickedAt;
    private boolean trackCaret, trackPointer, geometryUnsupported;
    private int geometryGeneration;
    private float lastGeometryX = Float.NaN, lastGeometryY = Float.NaN;
    private int geometryIdleCount, geometryErrorCount;

    static final long GEOMETRY_POLL_ACTIVE_LAN_MS = 250;
    static final long GEOMETRY_POLL_IDLE_LAN_MS = 500;
    static final long GEOMETRY_POLL_DEEP_IDLE_LAN_MS = 1000;
    static final long GEOMETRY_POLL_ACTIVE_P2P_MS = 750;
    static final long GEOMETRY_POLL_IDLE_P2P_MS = 1500;
    static final long GEOMETRY_POLL_DEEP_IDLE_P2P_MS = 2500;
    static final long MIC_POLL_LAN_MS = 4000;
    static final long MIC_POLL_LAN_ERROR_MS = 8000;
    static final long MIC_POLL_P2P_MS = 10000;
    static final long MIC_POLL_P2P_ERROR_MS = 15000;

    private boolean isP2pRoute() {
        return com.limelight.computers.DirectInviteTunnel.isEndpoint(host) ||
                (host != null && host.startsWith("127."));
    }

    static long geometryPollDelayMs(boolean p2p, boolean changed, boolean failed, int consecutiveCount) {
        if (failed) {
            int shift = Math.min(Math.max(consecutiveCount - 1, 0), 2);
            return p2p ? Math.min(5000L, 1500L << shift) : Math.min(4000L, 1000L << shift);
        }
        if (changed) {
            return p2p ? GEOMETRY_POLL_ACTIVE_P2P_MS : GEOMETRY_POLL_ACTIVE_LAN_MS;
        }
        if (consecutiveCount >= 2) {
            return p2p ? GEOMETRY_POLL_DEEP_IDLE_P2P_MS : GEOMETRY_POLL_DEEP_IDLE_LAN_MS;
        }
        return p2p ? GEOMETRY_POLL_IDLE_P2P_MS : GEOMETRY_POLL_IDLE_LAN_MS;
    }

    static boolean shouldContinueMicrophonePoll(boolean pollUnsupported, org.json.JSONObject status,
            Boolean supported, String requestedBackend) {
        if (pollUnsupported) return false;
        if (status != null) {
            if (Boolean.FALSE.equals(supported)) return false;
            if ("usbip".equals(requestedBackend)) return false;
        }
        return true;
    }

    static long microphonePollDelayMs(boolean p2p, boolean statusReceived) {
        if (p2p) return statusReceived ? MIC_POLL_P2P_MS : MIC_POLL_P2P_ERROR_MS;
        return statusReceived ? MIC_POLL_LAN_MS : MIC_POLL_LAN_ERROR_MS;
    }

    public SessionInputHints(Context context, String host, String session, String hostId, java.security.cert.X509Certificate certificate, String requestedMicrophoneBackend, Listener listener) {
        this.context = context.getApplicationContext();
        this.certificate = certificate;
        this.requestedMicrophoneBackend = requestedMicrophoneBackend;
        this.hostId = hostId;
        this.host = host; this.session = session; this.listener = listener;
    }

    public void setRunning(boolean active) {
        if (running == active) return;
        running = active;
        generation++;
        resetViewportPoll();
        cancelTap();
        ui.removeCallbacks(poll);
        if (active) {
            if (!microphonePollUnsupported) ui.post(poll);
            else listener.microphoneUse(false, null, true);
        } else listener.microphoneUse(false, null, false);
    }

    public void close() {
        setRunning(false);
        ui.removeCallbacksAndMessages(null);
        worker.shutdownNow();
    }

    public void cancelTap() { click++; pendingTap = false; ui.removeCallbacks(textProbe); }

    public void tapped() {
        cancelTap();
        boolean canShow = listener.canShowKeyboard();
        if (!running || textUnsupported || !canShow) return;
        pendingTap = true;
        clickedAt = SystemClock.elapsedRealtime();
        ui.postDelayed(textProbe, 150);
    }

    private com.limelight.nvstream.http.NvHTTP paired() throws Exception {
        if (paired == null) paired = new com.limelight.nvstream.http.NvHTTP(
                    new com.limelight.nvstream.http.ComputerDetails.AddressTuple(host, 48989), 48984, "",
                    certificate, com.limelight.binding.PlatformBinding.getCryptoProvider(context));
        return paired;
    }

    public void trackViewport(boolean caret, boolean pointer) {
        if (trackCaret == caret && trackPointer == pointer) return;
        trackCaret = caret;
        trackPointer = pointer;
        resetViewportPoll();
    }

    public void resetViewportPoll() {
        geometryGeneration++;
        lastGeometryX = Float.NaN;
        lastGeometryY = Float.NaN;
        geometryIdleCount = 0;
        geometryErrorCount = 0;
        ui.removeCallbacks(geometryPoll);
        if (running && !geometryUnsupported && (trackCaret || trackPointer)) ui.post(geometryPoll);
    }

    private final Runnable geometryPoll = new Runnable() {
        public void run() {
            final int epoch = geometryGeneration;
            final boolean caret = trackCaret;
            worker.execute(() -> {
                org.json.JSONObject point = null;
                long requestedAt = SystemClock.uptimeMillis();
                boolean unsupported = false;
                try {
                    org.json.JSONObject geom = DisplayInventoryClient.inputGeometry(context, host, session,
                            caret ? "viewportCaret" : "viewportPointer", paired(), hostId, false);
                    point = geom.optJSONObject(caret ? "caret" : "pointer");
                    if (point == null && caret) {
                        // Fall back to the pointer location when the host app draws a custom caret
                        // (e.g. Chromium/Electron/WeChat/QQ/VS Code) so the viewport zooms in on
                        // the tapped text field instead of shrinking the whole desktop.
                        point = geom.optJSONObject("pointer");
                    }
                } catch (DisplayInventoryClient.SessionError ex) {
                    unsupported = unavailable(ex.reason);
                } catch (Exception ignored) { }
                final boolean unavailable = unsupported;
                final float x = point == null ? Float.NaN : (float)point.optDouble("x");
                final float y = point == null ? Float.NaN : (float)point.optDouble("y");
                ui.post(() -> {
                    if (epoch != geometryGeneration || !running) return;
                    listener.viewportPosition(x, y, caret, requestedAt);
                    geometryUnsupported = unavailable;
                    if (!unavailable && (trackCaret || trackPointer)) {
                        boolean valid = Float.isFinite(x) && Float.isFinite(y);
                        boolean changed = valid && (!Float.isFinite(lastGeometryX) ||
                                Math.abs(x - lastGeometryX) > 1e-4f || Math.abs(y - lastGeometryY) > 1e-4f);
                        int count;
                        if (!valid) {
                            geometryErrorCount++;
                            geometryIdleCount = 0;
                            count = geometryErrorCount;
                        } else if (changed) {
                            lastGeometryX = x;
                            lastGeometryY = y;
                            geometryIdleCount = 0;
                            geometryErrorCount = 0;
                            count = 0;
                        } else {
                            geometryIdleCount++;
                            geometryErrorCount = 0;
                            count = geometryIdleCount;
                        }
                        ui.postDelayed(this, geometryPollDelayMs(isP2pRoute(), changed, !valid, count));
                    }
                });
            });
        }
    };

    private static boolean unavailable(String reason) {
        return "unsupported".equals(reason) || "feature_unavailable".equals(reason) || "invalid_request".equals(reason);
    }

    private org.json.JSONObject read(String action) {
        try {
            return DisplayInventoryClient.inputGeometry(context, host, session, action, paired(), hostId,
                    "usbip".equals(requestedMicrophoneBackend) && "virtualMicrophoneUse".equals(action));
        }
        catch (DisplayInventoryClient.SessionError error) {
            if (unavailable(error.reason)) ui.post(() -> {
                if ("textFocus".equals(action)) textUnsupported = true;
                else microphonePollUnsupported = true;
            });
        } catch (Exception ignored) { /* Transient loss: manual controls remain available. */ }
        return null;
    }

    private final Runnable textProbe = new Runnable() {
        public void run() {
            if (!running || checkingText || !listener.canShowKeyboard()) return;
            final int request = click;
            checkingText = true;
            worker.execute(() -> {
                org.json.JSONObject status = read("textFocus");
                boolean editable = status != null && status.optBoolean("active");
                ui.post(() -> {
                    checkingText = false;
                    if (!running || SystemClock.elapsedRealtime() - clickedAt > 1500) return;
                    if (click != request) {
                        if (pendingTap) { ui.removeCallbacks(this); ui.post(this); }
                    } else if (editable && listener.canShowKeyboard()) {
                        listener.showKeyboard();
                    }
                });
            });
        }
    };
    private boolean pendingTap;

    static Boolean microphoneSupported(org.json.JSONObject status, String requestedBackend) {
        if (status == null) return null;
        Boolean supported = status.opt("supported") instanceof Boolean ? (Boolean)status.opt("supported") : null;
        if (requestedBackend == null || Boolean.FALSE.equals(supported)) return supported;
        org.json.JSONArray offered = status.optJSONArray("backends");
        if (offered == null) return false;
        for (int i = 0; i < offered.length(); i++) {
            if (requestedBackend.equals(offered.opt(i))) return true;
        }
        return false;
    }

    static boolean microphoneDemand(org.json.JSONObject status, String requestedBackend) {
        // The USB endpoint is attached by manual sharing. Demand from another endpoint cannot start it.
        return !"usbip".equals(requestedBackend) && status != null && status.optBoolean("active");
    }

    private final Runnable poll = new Runnable() {
        public void run() {
            if (!running) return;
            int epoch = generation;
            worker.execute(() -> {
                org.json.JSONObject status = read("virtualMicrophoneUse");
                Boolean supported = microphoneSupported(status, requestedMicrophoneBackend);
                ui.post(() -> {
                    if (!running || generation != epoch) return;
                    listener.microphoneUse(microphoneDemand(status, requestedMicrophoneBackend), supported, true);
                    if (shouldContinueMicrophonePoll(microphonePollUnsupported, status, supported, requestedMicrophoneBackend)) {
                        ui.postDelayed(this, microphonePollDelayMs(isP2pRoute(), status != null));
                    }
                });
            });
        }
    };
}
