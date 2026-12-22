package com.limelight.piulink;

import android.Manifest;
import android.content.Context;
import android.content.pm.PackageManager;
import android.media.AudioDeviceInfo;
import android.media.AudioManager;
import android.os.Build;
import android.util.Base64;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.utils.NetHelper;

import org.json.JSONObject;

import java.security.cert.X509Certificate;

/**
 * Thin Android shell over pure-Rust AAudio input + mTLS `piulink-microphone-v1` engine
 * (`android_app/microphone.rs`). A stopped instance is never reused.
 */
public final class RemoteMicrophone {
    public interface Listener {
        void onReady(RemoteMicrophone source, String recordingDevice, String backend);
        void onStopped(RemoteMicrophone source, int message);
    }

    private final Context context;
    private final String host, session, requestedBackend;
    private final int port;
    private final X509Certificate pinnedHost;
    private final Listener listener;
    private volatile boolean stopped;
    private volatile String rustSessionId;
    private final Thread worker = new Thread(this::run, "PiuLink microphone");

    public RemoteMicrophone(Context context, String host, int port, String session,
                            X509Certificate pinnedHost, String requestedBackend, Listener listener) {
        this.context = context.getApplicationContext();
        this.host = host;
        this.port = port;
        this.session = session;
        this.pinnedHost = pinnedHost;
        this.requestedBackend = requestedBackend;
        this.listener = listener;
    }

    public void start() {
        worker.start();
    }

    public void stop() {
        stopped = true;
        String id = rustSessionId;
        if (id != null) {
            try {
                JSONObject p = new JSONObject();
                p.put("sessionId", id);
                PiuLinkRustBridge.invoke("micStop", p);
            } catch (Exception ignored) { }
        }
        worker.interrupt();
    }

    private void run() {
        int message = R.string.mic_connection_lost;
        try {
            if (context.checkCallingOrSelfPermission(Manifest.permission.RECORD_AUDIO)
                    != PackageManager.PERMISSION_GRANTED) {
                message = R.string.mic_capture_failed;
                return;
            }
            JSONObject params = new JSONObject();
            params.put("host", NetHelper.stripIpv6Zone(host));
            params.put("port", port);
            params.put("session", session);
            params.put("serverCertDerB64", Base64.encodeToString(pinnedHost.getEncoded(), Base64.NO_WRAP));
            if (requestedBackend != null && !requestedBackend.isEmpty()) {
                params.put("requestedBackend", requestedBackend);
            }
            // AND-2: When Bluetooth A2DP/LE Audio output is active, prefer the built-in mic
            // so Android does not downgrade the headset from A2DP stereo to HFP/SCO mono.
            int preferredInputDeviceId = findPreferredBuiltinMicIdForBluetoothOutput(context);
            if (preferredInputDeviceId != 0) {
                params.put("preferredInputDeviceId", preferredInputDeviceId);
                params.put("useVoiceCommunication", false);
            }
            JSONObject started = PiuLinkRustBridge.invoke("micStart", params);
            String id = started.getString("sessionId");
            rustSessionId = id;

            boolean notifiedReady = false;
            while (!stopped) {
                JSONObject pollParams = new JSONObject();
                pollParams.put("sessionId", id);
                JSONObject st = PiuLinkRustBridge.invoke("micPoll", pollParams);
                String state = st.optString("state", "stopped");
                if ("ready".equals(state)) {
                    if (!notifiedReady) {
                        notifiedReady = true;
                        String dev = st.optString("recordingDevice", "");
                        String backend = st.isNull("backend") ? null : st.optString("backend", null);
                        listener.onReady(this, dev, backend);
                    }
                } else if ("stopped".equals(state)) {
                    String reason = st.optString("stopReason", "connection_lost");
                    String err = st.optString("error", "");
                    if (!err.isEmpty()) {
                        LimeLog.warning("RemoteMicrophone (Rust) stopped: " + reason + " (" + err + ")");
                    }
                    message = mapReasonToMessage(reason);
                    break;
                }
                Thread.sleep(150);
            }
        } catch (InterruptedException ignored) {
            // Normal stop
        } catch (Exception e) {
            if (!stopped) {
                LimeLog.warning("RemoteMicrophone (Rust) error: " + e.getMessage());
            }
        } finally {
            String id = rustSessionId;
            if (id != null) {
                try {
                    JSONObject p = new JSONObject();
                    p.put("sessionId", id);
                    PiuLinkRustBridge.invoke("micStop", p);
                } catch (Exception ignored) { }
            }
            if (!stopped) {
                listener.onStopped(this, message);
            }
        }
    }

    private static int findPreferredBuiltinMicIdForBluetoothOutput(Context context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) {
            return 0;
        }
        AudioManager am = (AudioManager) context.getSystemService(Context.AUDIO_SERVICE);
        if (am == null) {
            return 0;
        }
        boolean btA2dpActive = false;
        for (AudioDeviceInfo out : am.getDevices(AudioManager.GET_DEVICES_OUTPUTS)) {
            int type = out.getType();
            if (type == AudioDeviceInfo.TYPE_BLUETOOTH_A2DP
                    || (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
                        && type == AudioDeviceInfo.TYPE_BLE_HEADSET)) {
                btA2dpActive = true;
                break;
            }
        }
        if (!btA2dpActive) {
            return 0;
        }
        for (AudioDeviceInfo in : am.getDevices(AudioManager.GET_DEVICES_INPUTS)) {
            if (in.getType() == AudioDeviceInfo.TYPE_BUILTIN_MIC) {
                return in.getId();
            }
        }
        return 0;
    }

    private static int mapReasonToMessage(String reason) {
        if (reason == null) return R.string.mic_connection_lost;
        switch (reason) {
            case "rejected_404": return R.string.mic_host_update;
            case "rejected_409": return R.string.mic_busy;
            case "rejected_503": return R.string.mic_host_unavailable;
            case "rejected_403": return R.string.mic_session_required;
            case "capture_failed": return R.string.mic_capture_failed;
            case "tls_failed": return R.string.mic_secure_connection;
            default: return R.string.mic_connection_lost;
        }
    }
}
