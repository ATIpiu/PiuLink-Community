package com.limelight.piulink;

import com.limelight.nvstream.jni.MoonBridge;
import java.io.IOException;

/**
 * Thin JNI facade over `engines/rust/tunnel` (replaces legacy Go `piulink-direct.aar`).
 */
public final class NativeTunnel {
    static {
        // Ensure libmoonlight-core.so (which links piulink_tunnel) is loaded.
        MoonBridge.getStageName(0);
    }

    private NativeTunnel() {}

    public static final class Session {
        private long handle;

        private Session(long rawHandle) {
            this.handle = rawHandle;
        }

        public synchronized boolean alive() {
            return handle != 0 && nativeAlive(handle);
        }

        public synchronized int fileTransferLocalPort() {
            return handle == 0 ? 0 : nativeFileTransferLocalPort(handle);
        }

        public synchronized String peerAddress() {
            return handle == 0 ? "" : nativePeerAddress(handle);
        }

        public synchronized String statsJSON() {
            return handle == 0 ? "{}" : nativeStatsJson(handle);
        }

        public synchronized void stop() {
            long h = handle;
            handle = 0;
            if (h != 0) {
                nativeDestroy(h);
            }
        }
    }

    public static Session start(String configJson) throws IOException {
        long h = nativeStart(configJson);
        if (h == 0) {
            throw new IOException("Could not establish PiuLink direct tunnel");
        }
        return new Session(h);
    }

    public static Session startOnNetwork(String configJson, String ifaceName, long networkHandle) throws IOException {
        long h = nativeStartOnNetwork(configJson, ifaceName, networkHandle);
        if (h == 0) {
            throw new IOException("Could not establish bound PiuLink direct tunnel");
        }
        return new Session(h);
    }

    public static String checkUpdate(String channel, String installedVersion) throws IOException {
        return nativeCheckUpdate(channel, installedVersion);
    }

    public static String prepareConfirmedUpdate(
            String channel,
            String installedVersion,
            String cacheDir,
            String seedPath,
            String confirmedVersion,
            String confirmedSha256) throws IOException {
        return nativePrepareConfirmedUpdate(
                channel,
                installedVersion,
                cacheDir,
                seedPath == null ? "" : seedPath,
                confirmedVersion,
                confirmedSha256);
    }

    private static native long nativeStart(String configJson) throws IOException;
    private static native long nativeStartOnNetwork(String configJson, String ifaceName, long networkHandle) throws IOException;
    private static native boolean nativeAlive(long handle);
    private static native int nativeFileTransferLocalPort(long handle);
    private static native String nativePeerAddress(long handle);
    private static native String nativeStatsJson(long handle);
    private static native void nativeDestroy(long handle);
    private static native String nativeCheckUpdate(String channel, String installedVersion) throws IOException;
    private static native String nativePrepareConfirmedUpdate(
            String channel,
            String installedVersion,
            String cacheDir,
            String seedPath,
            String version,
            String sha256) throws IOException;
}
