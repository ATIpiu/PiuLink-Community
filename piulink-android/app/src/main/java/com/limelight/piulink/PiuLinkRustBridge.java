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
    private static volatile boolean libraryLoaded = false;
    private static volatile String lastProbeJson = null;
    private static volatile String lastSelfTestJson = null;

    static {
        try {
            System.loadLibrary("moonlight-core");
            libraryLoaded = true;
        } catch (Throwable t) {
            Log.e(TAG, "Failed to load moonlight-core native library", t);
        }
    }

    private PiuLinkRustBridge() { }

    public static boolean isLibraryLoaded() {
        return libraryLoaded;
    }

    public static String getLastProbeJson() {
        return lastProbeJson;
    }

    public static String getLastSelfTestJson() {
        return lastSelfTestJson;
    }

    public static String initializeAndProbe(Context context) {
        if (!libraryLoaded) {
            Log.w(TAG, "Skipping Rust core probe: moonlight-core library not loaded");
            return null;
        }
        try {
            File filesDir = context != null ? context.getFilesDir() : null;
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

    public static native String nativeProbeCapabilities(String dataDir);

    public static native String nativeRunSelfTest(String dataDir);

    public static native boolean nativeSetAAudioEnabled(boolean enabled);

    public static native boolean nativeIsAAudioEnabled();

    public static native String nativeListComputers();

    public static native String nativeUpsertComputer(String recordJson);

    public static native boolean nativeRemoveComputer(String uuid);

    public static native String nativeGetStreamPrefs();

    public static native String nativeSaveStreamPrefs(String prefsJson);

    public static native String nativeSendWol(String mac, String targetHost, int port);
}
