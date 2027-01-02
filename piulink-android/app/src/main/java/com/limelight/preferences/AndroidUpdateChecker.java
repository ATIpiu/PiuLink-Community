package com.limelight.preferences;

import com.limelight.LimeLog;
import com.limelight.piulink.NativeTunnel;

import org.json.JSONException;
import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.OutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;

import javax.net.ssl.HttpsURLConnection;

/**
 * Signed update checker for Android.
 * <p>
 * Primary path uses {@link NativeTunnel#checkUpdate(String, String)} (Rust {@code ureq} + Ed25519).
 * If the native transport fails (for example behind an Android Wi-Fi HTTP proxy, VPN split-tunnel,
 * or Private DNS that Rust {@code ureq} cannot read), it falls back to Android's platform
 * {@link HttpsURLConnection} against the exact same allowed origins and verifies the detached
 * Ed25519 signature via {@link NativeTunnel#verifyUpdateCatalog(byte[], byte[], String, String)}
 * (fail-closed; unverified catalogs are never accepted).
 */
public final class AndroidUpdateChecker {
    static final String[] ALLOWED_METADATA_ORIGINS = new String[] {
            "https://piulink.atipiu.org:8443/updates/",
            "https://raw.githubusercontent.com/ATIpiu/PiuLink-Community/main/updates/"
    };

    private static final int MAX_CATALOG_BYTES = 256 * 1024;
    private static final int MAX_SIG_BYTES = 256;
    private static final int CONNECT_TIMEOUT_MS = 10_000;
    private static final int READ_TIMEOUT_MS = 12_000;

    public static final class ReleaseInfo {
        public final String version;
        public final String sha256;
        public final String tag;
        public final String name;
        public final String url;

        public ReleaseInfo(String version, String sha256, String tag, String name, String url) {
            this.version = version;
            this.sha256 = sha256;
            this.tag = tag;
            this.name = name;
            this.url = url;
        }
    }

    interface NativeChecker {
        String check(String channel, String installedVersion) throws IOException;
    }

    interface CatalogFetcher {
        byte[] fetch(String url, int maxBytes) throws IOException;
    }

    interface CatalogVerifier {
        String verifyAndCheck(byte[] catalogBytes, byte[] sigBytes, String channel, String installedVersion) throws IOException;
    }

    private AndroidUpdateChecker() {}

    public static ReleaseInfo check(String channel, String installedVersion) throws IOException {
        return checkInternal(
                channel,
                installedVersion,
                NativeTunnel::checkUpdate,
                AndroidUpdateChecker::fetchHttpsBytes,
                NativeTunnel::verifyUpdateCatalog,
                ALLOWED_METADATA_ORIGINS);
    }

    static ReleaseInfo checkInternal(
            String channel,
            String installedVersion,
            NativeChecker nativeChecker,
            CatalogFetcher fallbackFetcher,
            CatalogVerifier catalogVerifier,
            String[] origins) throws IOException {
        String normalizedInstalled = normalizeVersion(installedVersion);
        if (channel == null || channel.trim().isEmpty()) {
            throw new IOException("invalid update channel");
        }
        if (normalizedInstalled == null) {
            throw new IOException("invalid installed version");
        }

        IOException primaryError = null;
        try {
            String raw = nativeChecker.check(channel.trim(), normalizedInstalled);
            return parseReleaseJson(raw, normalizedInstalled);
        } catch (IOException e) {
            primaryError = e;
            LimeLog.warning("Native update check failed, retrying via Android HTTPS stack: " + e.getMessage());
        }

        StringBuilder fallbackErrors = new StringBuilder();
        for (String origin : origins) {
            try {
                byte[] catalog = fallbackFetcher.fetch(origin + "channels.json", MAX_CATALOG_BYTES);
                byte[] sig = fallbackFetcher.fetch(origin + "channels.json.sig", MAX_SIG_BYTES);
                String verifiedJson = catalogVerifier.verifyAndCheck(
                        catalog, sig, channel.trim(), normalizedInstalled);
                return parseReleaseJson(verifiedJson, normalizedInstalled);
            } catch (IOException err) {
                if (fallbackErrors.length() > 0) {
                    fallbackErrors.append("; ");
                }
                fallbackErrors.append(err.getMessage());
            }
        }

        String detail = fallbackErrors.length() > 0
                ? primaryError.getMessage() + "; fallback: " + fallbackErrors
                : primaryError.getMessage();
        throw new IOException(detail, primaryError);
    }

    static ReleaseInfo parseReleaseJson(String raw, String installedVersion) throws IOException {
        if (raw == null) {
            return null;
        }
        String trimmed = raw.trim();
        if (trimmed.isEmpty() || "null".equals(trimmed)) {
            return null;
        }
        try {
            JSONObject obj = new JSONObject(trimmed);
            String version = normalizeVersion(obj.optString("version", ""));
            String sha256 = obj.optString("sha256", "").trim();
            if (version == null || sha256.isEmpty()) {
                throw new IOException("invalid release metadata");
            }
            if (!isNewerVersion(version, installedVersion)) {
                return null;
            }
            return new ReleaseInfo(
                    version,
                    sha256,
                    obj.optString("tag", "").trim(),
                    obj.optString("name", "").trim(),
                    obj.optString("url", "").trim());
        } catch (JSONException e) {
            throw new IOException("invalid update response JSON: " + e.getMessage(), e);
        }
    }

    public static String normalizeVersion(String raw) {
        if (raw == null) return null;
        String s = raw.trim();
        while (!s.isEmpty() && (s.charAt(0) == 'v' || s.charAt(0) == 'V')) {
            s = s.substring(1);
        }
        return parseSemver(s) != null ? s : null;
    }

    public static boolean isNewerVersion(String candidate, String installed) {
        int[] c = parseSemver(candidate);
        int[] cur = parseSemver(installed);
        if (c == null || cur == null) {
            return false;
        }
        for (int i = 0; i < 3; i++) {
            if (c[i] != cur[i]) {
                return c[i] > cur[i];
            }
        }
        return false;
    }

    private static int[] parseSemver(String raw) {
        if (raw == null) return null;
        String s = raw.trim();
        while (!s.isEmpty() && (s.charAt(0) == 'v' || s.charAt(0) == 'V')) {
            s = s.substring(1);
        }
        String[] parts = s.split("\\.");
        if (parts.length != 3) return null;
        int[] out = new int[3];
        for (int i = 0; i < 3; i++) {
            if (parts[i].isEmpty()) return null;
            try {
                int v = Integer.parseInt(parts[i]);
                if (v < 0 || !Integer.toString(v).equals(parts[i])) {
                    return null;
                }
                out[i] = v;
            } catch (NumberFormatException e) {
                return null;
            }
        }
        return out;
    }

    static String prepareViaAndroid(String channel, String installed, File cache,
                                    String version, String sha256) throws IOException {
        if (!cache.isDirectory() && !cache.mkdirs()) throw new IOException("Update cache unavailable");
        IOException lastFailure = null;
        for (String origin : ALLOWED_METADATA_ORIGINS) {
            try {
                byte[] catalog = fetchHttpsBytes(origin + "channels.json", MAX_CATALOG_BYTES);
                byte[] signature = fetchHttpsBytes(origin + "channels.json.sig", MAX_SIG_BYTES);
                String raw = NativeTunnel.verifyUpdateCatalog(catalog, signature, channel, installed);
                if (raw == null || "null".equals(raw)) throw new IOException("No newer update available");
                JSONObject info = new JSONObject(raw);
                if (!version.equals(info.getString("version")) || !sha256.equals(info.getString("sha256"))) {
                    throw new IOException("The available release changed. Check for updates again.");
                }
                String release = "https://github.com/ATIpiu/PiuLink-Community/releases/download/"
                        + info.getString("tag") + "/" + info.getString("name");
                String cdn = info.optString("cdn_url", "");
                File staged = File.createTempFile("android-", ".part", cache);
                try {
                    try {
                        fetchPackage(release, staged, info.getLong("bytes"));
                    } catch (IOException failure) {
                        if (cdn.isEmpty()) throw failure;
                        fetchPackage(cdn, staged, info.getLong("bytes"));
                    }
                    // Rust rechecks the same signed catalog, rollback watermark, confirmation,
                    // byte count and SHA-256 before moving the installer into the channel cache.
                    return NativeTunnel.verifyDownloadedUpdate(catalog, signature, channel, installed,
                            staged.getName(), version, sha256);
                } finally {
                    if (staged.exists() && !staged.delete()) LimeLog.warning("Unable to remove partial update");
                }
            } catch (JSONException e) {
                lastFailure = new IOException("Invalid release metadata", e);
            } catch (IOException e) {
                lastFailure = e;
            }
        }
        throw lastFailure != null ? lastFailure : new IOException("No update origins");
    }

    private static void fetchPackage(String url, File target, long expected) throws IOException {
        URL current = new URL(url);
        for (int hop = 0; hop <= 5; hop++) {
            if (!"https".equalsIgnoreCase(current.getProtocol())) throw new IOException("Expected HTTPS update");
            HttpsURLConnection connection = (HttpsURLConnection)current.openConnection();
            connection.setConnectTimeout(CONNECT_TIMEOUT_MS);
            connection.setReadTimeout(READ_TIMEOUT_MS);
            connection.setInstanceFollowRedirects(false);
            connection.setUseCaches(false);
            connection.setRequestProperty("Accept-Encoding", "identity");
            try {
                int code = connection.getResponseCode();
                if (code == 301 || code == 302 || code == 303 || code == 307 || code == 308) {
                    String location = connection.getHeaderField("Location");
                    if (location == null) throw new IOException("Missing redirect location");
                    current = new URL(current, location);
                    continue;
                }
                if (code != HttpURLConnection.HTTP_OK) throw new IOException("Update server HTTP " + code);
                try (InputStream input = connection.getInputStream();
                     FileOutputStream output = new FileOutputStream(target)) {
                    copyExactPackage(input, output, expected);
                }
                return;
            } finally {
                connection.disconnect();
            }
        }
        throw new IOException("Too many update redirects");
    }

    static void copyExactPackage(InputStream in, OutputStream out, long expected) throws IOException {
        if (expected <= 0 || expected > (1L << 30)) throw new IOException("Invalid installer size");
        byte[] buffer = new byte[65536];
        int read;
        long remaining = expected;
        while ((read = in.read(buffer)) != -1) {
            if (read > remaining) throw new IOException("Installer exceeds declared size");
            out.write(buffer, 0, read);
            remaining -= read;
        }
        if (remaining != 0) throw new IOException("Incomplete installer");
    }

    private static byte[] fetchHttpsBytes(String urlStr, int maxBytes) throws IOException {
        URL url = new URL(urlStr);
        if (!"https".equalsIgnoreCase(url.getProtocol())) {
            throw new IOException("refusing non-HTTPS update metadata URL");
        }
        HttpURLConnection conn = (HttpURLConnection) url.openConnection();
        if (!(conn instanceof HttpsURLConnection)) {
            conn.disconnect();
            throw new IOException("expected HTTPS connection");
        }
        conn.setRequestMethod("GET");
        conn.setInstanceFollowRedirects(false);
        conn.setUseCaches(false);
        conn.setConnectTimeout(CONNECT_TIMEOUT_MS);
        conn.setReadTimeout(READ_TIMEOUT_MS);
        conn.setRequestProperty("Accept-Encoding", "identity");
        conn.setRequestProperty("Cache-Control", "no-cache");
        try {
            int code = conn.getResponseCode();
            if (code != HttpURLConnection.HTTP_OK) {
                throw new IOException("update server HTTP " + code);
            }
            try (InputStream in = conn.getInputStream();
                 ByteArrayOutputStream out = new ByteArrayOutputStream()) {
                byte[] buf = new byte[4096];
                int total = 0;
                int n;
                while ((n = in.read(buf)) != -1) {
                    total += n;
                    if (total > maxBytes) {
                        throw new IOException("release metadata too large");
                    }
                    out.write(buf, 0, n);
                }
                return out.toByteArray();
            }
        } finally {
            conn.disconnect();
        }
    }
}
