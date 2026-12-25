package com.limelight.piulink.host;

import android.util.Log;

/**
 * JNI bridge for the embedded Rust PiuLink Host engine exported from {@code libmoonlight-core.so}.
 */
public final class HostNativeBridge {
    private static final String TAG = "HostNativeBridge";
    private static final String ERROR_NOT_LOADED_JSON =
            "{\"ok\":false,\"error\":\"moonlight-core not loaded\"}";

    private static volatile boolean libraryLoaded = false;

    static {
        try {
            System.loadLibrary("moonlight-core");
            libraryLoaded = true;
        } catch (Throwable t) {
            Log.e(TAG, "Failed to load moonlight-core native library", t);
        }
    }

    private HostNativeBridge() {
    }

    public static boolean isLoaded() {
        return libraryLoaded;
    }

    // ---- Raw native declarations ----

    public static native String nativeHostStart(
            String dataDir,
            String deviceName,
            int basePort,
            int screenWidth,
            int screenHeight,
            int refreshHz);

    public static native String nativeHostStop();

    public static native String nativeHostStatus();

    public static native String nativeHostSubmitPin(String pin);

    public static native String nativeHostCancelPin();

    public static native String nativeHostDecideApproval(boolean allow);

    public static native String nativeHostListPeers();

    public static native String nativeHostRemovePeer(String uuid);

    public static native void nativeHostUpdateScreen(int width, int height, int refreshHz);

    public static native boolean nativeHostPushVideo(
            byte[] data,
            int offset,
            int length,
            boolean isKeyFrame,
            long ptsUs);

    public static native boolean nativeHostPushAudioOpus(byte[] data, int offset, int length);

    public static native String nativeHostPollEvents(int maxEvents);

    public static native void nativeHostSetClipboard(String text);

    public static native void nativeHostSetTextFocus(boolean active);

    public static native void nativeHostSetHevcSupported(boolean supported);

    public static native String nativeHostRotatePassword();

    public static native String nativeHostUpdateInvite(String action, String relayUrl);

    public static String start(
            String dataDir,
            String deviceName,
            int basePort,
            int screenWidth,
            int screenHeight,
            int refreshHz) {
        return hostStart(dataDir, deviceName, basePort, screenWidth, screenHeight, refreshHz);
    }

    public static String stop() { return hostStop(); }
    public static String status() { return hostStatus(); }
    public static String submitPin(String pin) { return hostSubmitPin(pin); }
    public static String cancelPin() { return hostCancelPin(); }
    public static String decideApproval(boolean allow) {
        if (!libraryLoaded) return ERROR_NOT_LOADED_JSON;
        try {
            String res = nativeHostDecideApproval(allow);
            return res != null ? res : "{\"ok\":true}";
        } catch (Throwable t) {
            Log.e(TAG, "nativeHostDecideApproval failed", t);
            return errorJson("nativeHostDecideApproval failed: " + safeMessage(t));
        }
    }
    public static String listPeers() { return hostListPeers(); }
    public static String removePeer(String uuid) { return hostRemovePeer(uuid); }
    public static void updateScreen(int width, int height, int refreshHz) { hostUpdateScreen(width, height, refreshHz); }
    public static boolean pushVideo(byte[] data, int offset, int length, boolean isKeyFrame, long ptsUs) {
        return hostPushVideo(data, offset, length, isKeyFrame, ptsUs);
    }
    public static boolean pushAudioOpus(byte[] data, int offset, int length) {
        return hostPushAudioOpus(data, offset, length);
    }
    public static String pollEvents(int maxEvents) { return hostPollEvents(maxEvents); }
    public static void setClipboard(String text) { hostSetClipboard(text); }
    public static void setTextFocus(boolean active) { hostSetTextFocus(active); }
    public static void setHevcSupported(boolean supported) { hostSetHevcSupported(supported); }
    public static String rotatePassword() { return hostRotatePassword(); }
    public static String updateInvite(String action, String relayUrl) { return hostUpdateInvite(action, relayUrl); }

    // ---- Safe wrapper methods ----

    public static String hostStart(
            String dataDir,
            String deviceName,
            int basePort,
            int screenWidth,
            int screenHeight,
            int refreshHz) {
        if (!libraryLoaded) {
            return ERROR_NOT_LOADED_JSON;
        }
        try {
            String res = nativeHostStart(
                    dataDir != null ? dataDir : "",
                    deviceName != null ? deviceName : "Android",
                    basePort,
                    screenWidth,
                    screenHeight,
                    refreshHz);
            return res != null ? res : "{\"ok\":false,\"error\":\"null native response\"}";
        } catch (Throwable t) {
            Log.e(TAG, "nativeHostStart failed", t);
            return errorJson("nativeHostStart failed: " + safeMessage(t));
        }
    }

    public static String hostStop() {
        if (!libraryLoaded) {
            return ERROR_NOT_LOADED_JSON;
        }
        try {
            String res = nativeHostStop();
            return res != null ? res : "{\"ok\":true}";
        } catch (Throwable t) {
            Log.e(TAG, "nativeHostStop failed", t);
            return errorJson("nativeHostStop failed: " + safeMessage(t));
        }
    }

    public static String hostStatus() {
        if (!libraryLoaded) {
            return ERROR_NOT_LOADED_JSON;
        }
        try {
            String res = nativeHostStatus();
            return res != null ? res : "{\"ok\":false,\"running\":false}";
        } catch (Throwable t) {
            Log.e(TAG, "nativeHostStatus failed", t);
            return errorJson("nativeHostStatus failed: " + safeMessage(t));
        }
    }

    public static String hostSubmitPin(String pin) {
        if (!libraryLoaded) {
            return ERROR_NOT_LOADED_JSON;
        }
        try {
            String res = nativeHostSubmitPin(pin != null ? pin : "");
            return res != null ? res : "{\"ok\":false,\"error\":\"null native response\"}";
        } catch (Throwable t) {
            Log.e(TAG, "nativeHostSubmitPin failed", t);
            return errorJson("nativeHostSubmitPin failed: " + safeMessage(t));
        }
    }

    public static String hostCancelPin() {
        if (!libraryLoaded) {
            return ERROR_NOT_LOADED_JSON;
        }
        try {
            String res = nativeHostCancelPin();
            return res != null ? res : "{\"ok\":true}";
        } catch (Throwable t) {
            Log.e(TAG, "nativeHostCancelPin failed", t);
            return errorJson("nativeHostCancelPin failed: " + safeMessage(t));
        }
    }

    public static String hostListPeers() {
        if (!libraryLoaded) {
            return ERROR_NOT_LOADED_JSON;
        }
        try {
            String res = nativeHostListPeers();
            return res != null ? res : "{\"ok\":true,\"peers\":[]}";
        } catch (Throwable t) {
            Log.e(TAG, "nativeHostListPeers failed", t);
            return errorJson("nativeHostListPeers failed: " + safeMessage(t));
        }
    }

    public static String hostRemovePeer(String uuid) {
        if (!libraryLoaded) {
            return ERROR_NOT_LOADED_JSON;
        }
        try {
            String res = nativeHostRemovePeer(uuid != null ? uuid : "");
            return res != null ? res : "{\"ok\":false,\"error\":\"null native response\"}";
        } catch (Throwable t) {
            Log.e(TAG, "nativeHostRemovePeer failed", t);
            return errorJson("nativeHostRemovePeer failed: " + safeMessage(t));
        }
    }

    public static void hostUpdateScreen(int width, int height, int refreshHz) {
        if (!libraryLoaded || width <= 0 || height <= 0) {
            return;
        }
        try {
            nativeHostUpdateScreen(width, height, refreshHz);
        } catch (Throwable t) {
            Log.e(TAG, "nativeHostUpdateScreen failed", t);
        }
    }

    public static boolean hostPushVideo(
            byte[] data,
            int offset,
            int length,
            boolean isKeyFrame,
            long ptsUs) {
        if (!libraryLoaded || data == null || offset < 0 || length <= 0 || offset + length > data.length) {
            return false;
        }
        try {
            return nativeHostPushVideo(data, offset, length, isKeyFrame, ptsUs);
        } catch (Throwable t) {
            Log.e(TAG, "nativeHostPushVideo failed", t);
            return false;
        }
    }

    public static boolean hostPushAudioOpus(byte[] data, int offset, int length) {
        if (!libraryLoaded || data == null || offset < 0 || length <= 0 || offset + length > data.length) {
            return false;
        }
        try {
            return nativeHostPushAudioOpus(data, offset, length);
        } catch (Throwable t) {
            Log.e(TAG, "nativeHostPushAudioOpus failed", t);
            return false;
        }
    }

    public static String hostPollEvents(int maxEvents) {
        if (!libraryLoaded) {
            return "{\"ok\":false,\"events\":[],\"error\":\"moonlight-core not loaded\"}";
        }
        int clamped = Math.max(1, maxEvents);
        try {
            String res = nativeHostPollEvents(clamped);
            return res != null ? res : "{\"ok\":true,\"events\":[]}";
        } catch (Throwable t) {
            Log.e(TAG, "nativeHostPollEvents failed", t);
            return "{\"ok\":false,\"events\":[],\"error\":\"" + escapeJson(safeMessage(t)) + "\"}";
        }
    }

    public static void hostSetClipboard(String text) {
        if (!libraryLoaded || text == null) {
            return;
        }
        try {
            nativeHostSetClipboard(text);
        } catch (Throwable t) {
            Log.e(TAG, "nativeHostSetClipboard failed", t);
        }
    }

    public static void hostSetTextFocus(boolean active) {
        if (!libraryLoaded) {
            return;
        }
        try {
            nativeHostSetTextFocus(active);
        } catch (Throwable t) {
            Log.e(TAG, "nativeHostSetTextFocus failed", t);
        }
    }

    public static void hostSetHevcSupported(boolean supported) {
        if (!libraryLoaded) {
            return;
        }
        try {
            nativeHostSetHevcSupported(supported);
        } catch (Throwable t) {
            Log.e(TAG, "nativeHostSetHevcSupported failed", t);
        }
    }

    public static String hostRotatePassword() {
        if (!libraryLoaded) {
            return ERROR_NOT_LOADED_JSON;
        }
        try {
            String res = nativeHostRotatePassword();
            return res != null ? res : ERROR_NOT_LOADED_JSON;
        } catch (Throwable t) {
            Log.e(TAG, "nativeHostRotatePassword failed", t);
            return errorJson("nativeHostRotatePassword failed: " + safeMessage(t));
        }
    }

    public static String hostUpdateInvite(String action, String relayUrl) {
        if (!libraryLoaded) {
            return ERROR_NOT_LOADED_JSON;
        }
        try {
            String res = nativeHostUpdateInvite(
                    action != null ? action : "",
                    relayUrl != null ? relayUrl : "");
            return res != null ? res : "{\"ok\":false,\"error\":\"null native response\"}";
        } catch (Throwable t) {
            Log.e(TAG, "nativeHostUpdateInvite failed", t);
            return errorJson("nativeHostUpdateInvite failed: " + safeMessage(t));
        }
    }

    private static String errorJson(String message) {
        return "{\"ok\":false,\"error\":\"" + escapeJson(message) + "\"}";
    }

    private static String safeMessage(Throwable t) {
        String msg = t.getMessage();
        return msg != null ? msg : t.getClass().getSimpleName();
    }

    private static String escapeJson(String value) {
        if (value == null) {
            return "";
        }
        StringBuilder sb = new StringBuilder(value.length() + 8);
        for (int i = 0; i < value.length(); i++) {
            char c = value.charAt(i);
            switch (c) {
                case '\\':
                    sb.append("\\\\");
                    break;
                case '"':
                    sb.append("\\\"");
                    break;
                case '\n':
                    sb.append("\\n");
                    break;
                case '\r':
                    sb.append("\\r");
                    break;
                case '\t':
                    sb.append("\\t");
                    break;
                default:
                    if (c < 0x20) {
                        sb.append(' ');
                    } else {
                        sb.append(c);
                    }
                    break;
            }
        }
        return sb.toString();
    }
}
