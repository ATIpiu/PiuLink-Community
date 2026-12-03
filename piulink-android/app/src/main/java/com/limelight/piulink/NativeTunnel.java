package com.limelight.piulink;

import com.limelight.nvstream.jni.MoonBridge;
import java.io.IOException;
import java.util.concurrent.atomic.AtomicLong;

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
        private final AtomicLong handle;

        private Session(long rawHandle) {
            this.handle = new AtomicLong(rawHandle);
        }

        public boolean alive() {
            long h = handle.get();
            return h != 0 && nativeAlive(h);
        }

        public int fileTransferLocalPort() {
            long h = handle.get();
            return h == 0 ? 0 : nativeFileTransferLocalPort(h);
        }

        public String peerAddress() {
            long h = handle.get();
            return h == 0 ? "" : nativePeerAddress(h);
        }

        public String statsJSON() {
            long h = handle.get();
            return h == 0 ? "{}" : nativeStatsJson(h);
        }

        public void stop() {
            long h = handle.getAndSet(0);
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
