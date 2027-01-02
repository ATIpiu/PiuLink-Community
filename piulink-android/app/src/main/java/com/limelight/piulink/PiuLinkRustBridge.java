package com.limelight.piulink;

import android.content.Context;
import android.util.Log;

import com.limelight.LimeLog;

import java.io.File;

/**
 * Thin Java bridge to the pure-Rust {@code piulink-client-app} + NDK AAudio / AMediaCodec
 * capabilities exported from {@code libmoonlight-core.so}.
 */
public final class PiuLinkRustBridge {
    private static final String TAG = "PiuLinkRustBridge";
    private static final Object appInitLock = new Object();
    private static volatile boolean libraryLoaded = false;
    private static volatile boolean appInitialized = false;
    private static volatile Context appContext = null;
    private static volatile String lastProbeJson = null;
    private static volatile String lastSelfTestJson = null;
    private static volatile Runnable ndkFirstFrameListener = null;

    public static void setNdkFirstFrameListener(Runnable listener) {
        ndkFirstFrameListener = listener;
        if (listener != null && libraryLoaded && nativeGetNdkDecodedFrames() > 0) {
            listener.run();
        }
    }

    public static void onNdkFirstFrameRendered() {
        Runnable listener = ndkFirstFrameListener;
        if (listener != null) {
            listener.run();
        }
    }

    static {
        try {
            System.loadLibrary("moonlight-core");
            libraryLoaded = true;
        } catch (Throwable t) {
            Log.e(TAG, "Failed to load moonlight-core native library", t);
        }
    }

    private PiuLinkRustBridge() { }

    static java.io.File updateCache() throws java.io.IOException {
        Context context = appContext;
        if (context == null) throw new java.io.IOException("Android update cache is unavailable");
        return new java.io.File(context.getCacheDir(), "updates");
    }

    public static void setAppContext(Context context) {
        if (context != null) {
            Context app = context.getApplicationContext();
            appContext = app != null ? app : context;
        }
    }

    public static void ensureAppInitialized(Context context) {
        setAppContext(context);
        if (!libraryLoaded || appInitialized) {
            return;
        }
        synchronized (appInitLock) {
            if (appInitialized) {
                return;
            }
            Context ctx = appContext;
            File filesDir = ctx != null ? ctx.getFilesDir() : null;
            String dataDir = filesDir != null ? filesDir.getAbsolutePath() : "";
            String appInitJson;
            synchronized (com.limelight.binding.crypto.AndroidCryptoProvider.class) {
                appInitJson = nativeInitApp(dataDir);
            }
            appInitialized = true;
            Log.i(TAG, "Rust AndroidAppEngine init: " + appInitJson);
            LimeLog.info("PiuLinkRustBridge appInit: " + appInitJson);
        }
    }

    public static String initializeAndProbe(Context context) {
        if (!libraryLoaded) {
            Log.w(TAG, "Skipping Rust core probe: moonlight-core library not loaded");
            return null;
        }
        try {
            ensureAppInitialized(context);
            Context ctx = context != null ? context : appContext;
            File filesDir = ctx != null ? ctx.getFilesDir() : null;
            String dataDir = filesDir != null ? filesDir.getAbsolutePath() : "";
            String probeJson = nativeProbeCapabilities(dataDir);
            lastProbeJson = probeJson;
            Log.i(TAG, "Rust core capability probe: " + probeJson);
            LimeLog.info("PiuLinkRustBridge probe: " + probeJson);
            return probeJson;
        } catch (Throwable t) {
            Log.e(TAG, "Rust core capability probe failed", t);
            return null;
        }
    }

    public static String runSelfTest(Context context) {
        if (!libraryLoaded) {
            Log.w(TAG, "Skipping Rust core self-test: moonlight-core library not loaded");
            return null;
        }
        try {
            File filesDir = context != null ? context.getFilesDir() : null;
            String dataDir = filesDir != null ? filesDir.getAbsolutePath() : "";
            String reportJson = nativeRunSelfTest(dataDir);
            lastSelfTestJson = reportJson;
            Log.i(TAG, "Rust core self-test: " + reportJson);
            LimeLog.info("PiuLinkRustBridge self-test: " + reportJson);
            return reportJson;
        } catch (Throwable t) {
            Log.e(TAG, "Rust core self-test failed", t);
            return null;
        }
    }

    public static String invoke(String method, String paramsJson) {
        if (!libraryLoaded) {
            return "{\"ok\":false,\"error\":\"moonlight-core not loaded\"}";
        }
        try {
            ensureAppInitialized(null);
            return nativeInvoke(method, paramsJson != null ? paramsJson : "{}");
        } catch (Throwable t) {
            Log.e(TAG, "Rust invoke failed: " + method, t);
            return "{\"ok\":false,\"error\":\"invoke exception\"}";
        }
    }

    public static org.json.JSONObject invoke(String method, org.json.JSONObject params) throws java.io.IOException {
        String raw = invoke(method, params != null ? params.toString() : "{}");
        try {
            org.json.JSONObject env = new org.json.JSONObject(raw);
            if (!env.optBoolean("ok", false)) {
                throw new java.io.IOException(env.optString("error", "Rust invoke failed: " + method));
            }
            org.json.JSONObject data = env.optJSONObject("data");
            return data != null ? data : new org.json.JSONObject();
        } catch (org.json.JSONException e) {
            throw new java.io.IOException("Invalid Rust JSON response for " + method + ": " + e.getMessage(), e);
        }
    }

    public static native String nativeInitApp(String dataDir);

    public static native String nativeInvoke(String method, String paramsJson);

    public static native String nativeProbeCapabilities(String dataDir);

    public static native String nativeRunSelfTest(String dataDir);

    public static void muteDisconnectedAudio(boolean muted) {
        if (libraryLoaded) nativeSetAAudioMuted(muted);
    }

    private static native void nativeSetAAudioMuted(boolean muted);

    public static native boolean nativeSetAAudioEnabled(boolean enabled);

    public static native boolean nativeIsAAudioEnabled();

    public static native boolean nativeAttachStreamSurface(Object surface, boolean initial);

    public static native void nativeDetachStreamSurface();

    public static native boolean nativeSetNdkVideoEnabled(boolean enabled);

    public static native boolean nativeIsNdkVideoActive();

    public static native long nativeGetNdkDecodedFrames();
    public static native long nativeGetNdkFrameAges();

    public static native short nativeTranslateKeyCode(int keycode);

    public static native int nativeClassifyTouchpadTap(
            int actionIndex,
            int maximumPointerCount,
            int pointerCountBeforeUp,
            boolean gestureWasCancelled,
            boolean gestureMoved,
            boolean gestureDragged,
            boolean gestureScrolled,
            boolean withinTapBounds,
            long elapsedMs,
            long tapTimeoutMs);

    public static native int nativeRelativeMouseUpdate(int deviceId, float dx, float dy);

    public static native void nativeRelativeMouseReset();

    public static native boolean nativeHeldKeysPress(int device, int source, short key, byte modifier);

    public static native boolean nativeHeldKeysRelease(int device, int source, short key);

    public static native boolean nativeHeldKeysContains(short key);

    public static native byte nativeHeldKeysModifiers();

    public static native void nativeHeldKeysClear();

    public static native String nativeFormatHud(
            String mode,
            int rttMs,
            int rttVarMs,
            int targetKbps,
            String route,
            String extra);

    public static native String nativeFormatHudLogLine(
            int rttMs,
            int rttVarMs,
            int targetKbps,
            String route);

    public static boolean isLibraryLoaded() {
        return libraryLoaded;
    }

    public static native String nativeListComputers();

    public static native String nativeUpsertComputer(String recordJson);

    public static native boolean nativeRemoveComputer(String uuid);

    public static native String nativeGetStreamPrefs();

    public static native String nativeSaveStreamPrefs(String prefsJson);

    public static native byte[] nativeBuildWolPacket(String mac);
    public static native String nativeSendWol(String mac, String targetHost, int port);
}
