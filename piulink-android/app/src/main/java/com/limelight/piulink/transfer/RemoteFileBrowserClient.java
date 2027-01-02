package com.limelight.piulink.transfer;

import android.content.ContentResolver;
import android.content.ContentValues;
import android.content.Context;
import android.net.Network;
import android.net.Uri;
import android.os.Build;
import android.os.Environment;
import android.provider.MediaStore;

import com.limelight.binding.PlatformBinding;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.piulink.access.DeviceAccessFlow;
import com.limelight.utils.NetHelper;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.BufferedOutputStream;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;

import javax.net.ssl.HttpsURLConnection;

/**
 * Companion mTLS client for browsing remote PC directories and downloading files to Android.
 */
public final class RemoteFileBrowserClient {
    public static final class RootItem {
        public final String label;
        public final String path;
        public final String kind;

        public RootItem(String label, String path, String kind) {
            this.label = label;
            this.path = path;
            this.kind = kind;
        }
    }

    public static final class FileEntry {
        public final String name;
        public final String path;
        public final boolean isDir;
        public final long size;
        public final long modifiedMs;

        public FileEntry(String name, String path, boolean isDir, long size, long modifiedMs) {
            this.name = name;
            this.path = path;
            this.isDir = isDir;
            this.size = size;
            this.modifiedMs = modifiedMs;
        }
    }

    public static final class DirectoryListing {
        public final String path;
        public final String parent;
        public final List<FileEntry> entries;
        public final boolean truncated;

        public DirectoryListing(String path, String parent, List<FileEntry> entries, boolean truncated) {
            this.path = path;
            this.parent = parent;
            this.entries = entries;
            this.truncated = truncated;
        }
    }

    public interface DownloadProgress {
        void onProgress(long receivedBytes, long totalBytes);
    }

    private RemoteFileBrowserClient() {}

    public static List<RootItem> listRoots(Context context, String host, ComputerDetails computer) throws Exception {
        JSONObject res = requestJson(context, host, computer, "GET", "/v1/transfer/roots", null);
        JSONArray arr = res.optJSONArray("roots");
        List<RootItem> roots = new ArrayList<>();
        if (arr != null) {
            for (int i = 0; i < arr.length(); i++) {
                JSONObject o = arr.optJSONObject(i);
                if (o == null) continue;
                roots.add(new RootItem(
                        o.optString("label", o.optString("path", "")),
                        o.optString("path", ""),
                        o.optString("kind", "dir")));
            }
        }
        return roots;
    }

    public static DirectoryListing listDirectory(Context context, String host, ComputerDetails computer, String path) throws Exception {
        JSONObject req = new JSONObject().put("path", path);
        JSONObject res = requestJson(context, host, computer, "POST", "/v1/transfer/list", req);
        String resolvedPath = res.optString("path", path);
        String parent = res.isNull("parent") ? null : res.optString("parent", null);
        boolean truncated = res.optBoolean("truncated", false);
        JSONArray arr = res.optJSONArray("entries");
        List<FileEntry> entries = new ArrayList<>();
        if (arr != null) {
            for (int i = 0; i < arr.length(); i++) {
                JSONObject o = arr.optJSONObject(i);
                if (o == null) continue;
                entries.add(new FileEntry(
                        o.optString("name", ""),
                        o.optString("path", ""),
                        o.optBoolean("isDir", false),
                        o.optLong("size", 0),
                        o.optLong("modifiedMs", 0)));
            }
        }
        return new DirectoryListing(resolvedPath, parent, entries, truncated);
    }

    static boolean requiresPermanentTrust(int status, String body) {
        if (status != 403 || body == null) return false;
        try {
            return "permanent_trust_required".equals(new JSONObject(body).optString("error"));
        } catch (org.json.JSONException invalid) {
            return false;
        }
    }

    private static String errorBody(HttpsURLConnection conn) {
        try (InputStream input = conn.getErrorStream()) {
            if (input == null) return "";
            byte[] buffer = new byte[4096];
            int used = 0;
            while (used < buffer.length) {
                int count = input.read(buffer, used, buffer.length - used);
                if (count <= 0) break;
                used += count;
            }
            return new String(buffer, 0, used, StandardCharsets.UTF_8);
        } catch (IOException ignored) {
            return "";
        }
    }

    public static String downloadToDownloads(
            Context context,
            String host,
            ComputerDetails computer,
            String remotePath,
            String fileName,
            DownloadProgress progress,
            android.os.CancellationSignal cancel
    ) throws Exception {
        checkCancelled(cancel);
        Network direct = NetHelper.getBindableLocalNetworkForAddress(context, NetHelper.stripIpv6Zone(host));
        try {
            return download(context, host, computer, remotePath, fileName, progress, direct, cancel);
        } catch (IOException denied) {
            if (direct == null || !NetHelper.isNetworkBindingDenied(denied)
                    || Thread.currentThread().isInterrupted()) throw denied;
            NetHelper.noteDirectNetworkBindingDenied(direct);
            return download(context, host, computer, remotePath, fileName, progress, null, cancel);
        }
    }

    static long copyDownload(InputStream in, OutputStream out, long total, DownloadProgress progress,
                             android.os.CancellationSignal cancel) throws IOException {
        long received = 0;
        byte[] buf = new byte[65536];
        long lastNotify = 0;
        for (;;) {
            checkCancelled(cancel);
            int n = in.read(buf);
            checkCancelled(cancel);
            if (n < 0) break;
            if (received + n > TransferIo.MAX_BYTES) throw new IOException("下载文件超过 2 GiB 上限");
            if (total >= 0 && received + n > total) throw new IOException("Download exceeds declared size");
            out.write(buf, 0, n);
            received += n;
            long now = android.os.SystemClock.elapsedRealtime();
            if (progress != null && received != total && now - lastNotify >= 150) {
                lastNotify = now;
                progress.onProgress(received, total);
            }
        }
        if (total >= 0 && received != total) {
            throw new IOException("Incomplete download: expected " + total + " bytes, received " + received);
        }
        out.flush();
        return received;
    }

    private static void checkCancelled(android.os.CancellationSignal cancel) throws java.io.InterruptedIOException {
        cancel.throwIfCanceled();
        if (Thread.currentThread().isInterrupted()) throw new java.io.InterruptedIOException();
    }

    private static String download(Context context, String host, ComputerDetails computer, String remotePath,
                                   String fileName, DownloadProgress progress, Network network,
                                   android.os.CancellationSignal cancel) throws Exception {
        checkCancelled(cancel);
        HttpsURLConnection conn = openCompanionConnection(context, host, computer, "POST", "/v1/transfer/download", 120000, network);
        try {
            cancel.setOnCancelListener(() -> new Thread(conn::disconnect, "transfer-cancel").start());
            checkCancelled(cancel);
            byte[] body = new JSONObject().put("path", remotePath).toString().getBytes(StandardCharsets.UTF_8);
            conn.setDoOutput(true);
            conn.setRequestProperty("Content-Type", "application/json; charset=utf-8");
            conn.setFixedLengthStreamingMode(body.length);
            try (OutputStream out = conn.getOutputStream()) {
                out.write(body);
            }
            int code = conn.getResponseCode();
            if (code == 403 && requiresPermanentTrust(code, errorBody(conn))) {
                throw new IOException(context.getString(com.limelight.R.string.transfer_permanent_trust_required));
            }
            if (code == 404) {
                throw new IOException("电脑端版本较旧或文件不存在，请更新电脑端 PiuLink Host");
            }
            if (code != 200) {
                throw new IOException("下载失败 (HTTP " + code + ")");
            }
            long total = Build.VERSION.SDK_INT >= 24 ? conn.getContentLengthLong() : conn.getContentLength();
            if (total > TransferIo.MAX_BYTES) {
                throw new IOException("下载文件超过 2 GiB 上限");
            }
            File spaceProbeDir = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS);
            if (spaceProbeDir == null || !spaceProbeDir.exists()) {
                spaceProbeDir = context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS);
            }
            if (spaceProbeDir != null && spaceProbeDir.exists()) {
                android.os.StatFs stats = new android.os.StatFs(spaceProbeDir.getAbsolutePath());
                long needed = (total > 0 ? total : 0L) + 100L * 1024L * 1024L;
                if (stats.getAvailableBytes() < needed) {
                    throw new IOException("手机剩余存储空间不足");
                }
            }
            String safeName = sanitizeFilename(fileName);
            String savedLabel;
            OutputStream destStream = null;
            Uri createdUri = null;
            File destFile = null;
            try {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    ContentResolver resolver = context.getContentResolver();
                    ContentValues values = new ContentValues();
                    values.put(MediaStore.Downloads.DISPLAY_NAME, safeName);
                    values.put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS + "/PiuLink");
                    values.put(MediaStore.Downloads.IS_PENDING, 1);
                    createdUri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values);
                    if (createdUri == null) throw new IOException("无法在下载目录创建文件");
                    destStream = resolver.openOutputStream(createdUri);
                    if (destStream == null) throw new IOException("无法写入下载目录");
                    savedLabel = "Download/PiuLink/" + safeName;
                } else {
                    File dir = new File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), "PiuLink");
                    if (!dir.exists() && !dir.mkdirs()) {
                        dir = new File(context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS), "PiuLink");
                        //noinspection ResultOfMethodCallIgnored
                        dir.mkdirs();
                    }
                    destFile = uniqueFile(dir, safeName);
                    destStream = new BufferedOutputStream(new FileOutputStream(destFile), 65536);
                    savedLabel = destFile.getAbsolutePath();
                }

                long received;
                // The destination was already allocated. Close it even if opening the source fails.
                try (OutputStream out = destStream; InputStream in = conn.getInputStream()) {
                    received = copyDownload(in, out, total, progress, cancel);
                }
                checkCancelled(cancel);

                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q && createdUri != null) {
                    ContentValues done = new ContentValues();
                    done.put(MediaStore.Downloads.IS_PENDING, 0);
                    if (context.getContentResolver().update(createdUri, done, null, null) != 1) {
                        throw new IOException("无法提交下载文件到媒体库");
                    }
                }
                if (progress != null) progress.onProgress(received, total > 0 ? total : received);
                return savedLabel;
            } catch (Exception e) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q && createdUri != null) {
                    try { context.getContentResolver().delete(createdUri, null, null); } catch (Exception ignored) {}
                } else if (destFile != null && destFile.exists()) {
                    //noinspection ResultOfMethodCallIgnored
                    destFile.delete();
                }
                throw e;
            }
        } finally {
            cancel.setOnCancelListener(null);
            conn.disconnect();
        }
    }

    private static JSONObject requestJson(
            Context context, String host, ComputerDetails computer, String method, String path, JSONObject payload
    ) throws Exception {
        if (computer == null || computer.serverCert == null) {
            throw new IOException("未找到电脑配对证书");
        }
        String cleanHost = NetHelper.stripIpv6Zone(host);
        int companionPort = DeviceAccessFlow.companionPort(context, computer.uuid, cleanHost);
        JSONObject rpc = new JSONObject();
        rpc.put("host", cleanHost);
        rpc.put("port", companionPort);
        rpc.put("method", method);
        rpc.put("path", path);
        rpc.put("serverCertDerB64", android.util.Base64.encodeToString(
                computer.serverCert.getEncoded(), android.util.Base64.NO_WRAP));
        if (payload != null) {
            rpc.put("body", payload.toString());
            rpc.put("contentType", "application/json; charset=utf-8");
        }
        String raw = com.limelight.piulink.PiuLinkRustBridge.invoke("companionHttpsRequest", rpc.toString());
        JSONObject resp = new JSONObject(raw);
        if (!resp.optBoolean("ok", false)) {
            throw new IOException(resp.optString("error", "Rust companion request failed"));
        }
        JSONObject data = resp.optJSONObject("data");
        int code = data != null ? data.optInt("status", 0) : 0;
        if (code == 403 && data != null && requiresPermanentTrust(code, data.optString("body", ""))) {
            throw new IOException(context.getString(com.limelight.R.string.transfer_permanent_trust_required));
        }
        if (code == 404) {
            throw new IOException("电脑端暂不支持远程浏览文件，请更新电脑端 PiuLink Host");
        }
        if (code != 200) {
            throw new IOException("请求失败 (HTTP " + code + ")");
        }
        String body = data != null ? data.optString("body", "{}") : "{}";
        com.limelight.LimeLog.info("RemoteFileBrowserClient." + path + " via Rust: HTTP 200");
        return new JSONObject(body);
    }

    private static HttpsURLConnection openCompanionConnection(
            Context context, String host, ComputerDetails computer, String method, String path, int readTimeoutMs, Network network
    ) throws Exception {
        if (computer == null || computer.serverCert == null) {
            throw new IOException("未找到电脑配对证书");
        }
        String cleanHost = NetHelper.stripIpv6Zone(host);
        String authorityHost = NetHelper.formatAuthorityHost(cleanHost);
        int companionPort = DeviceAccessFlow.companionPort(context, computer.uuid, cleanHost);
        URL url = new URL("https://" + authorityHost + ":" + companionPort + path);
        HttpsURLConnection conn = (HttpsURLConnection) (network == null ? url.openConnection() : network.openConnection(url));
        new NvHTTP(new ComputerDetails.AddressTuple(cleanHost, companionPort), 0, "",
                computer.serverCert, PlatformBinding.getCryptoProvider(context))
                .configurePairedCompanion(conn);
        conn.setInstanceFollowRedirects(false);
        conn.setConnectTimeout(8000);
        conn.setReadTimeout(readTimeoutMs);
        conn.setRequestMethod(method);
        return conn;
    }

    private static String sanitizeFilename(String raw) {
        if (raw == null || raw.trim().isEmpty()) return "download.bin";
        String cleaned = raw.replaceAll("[\\\\/:*?\"<>|\\p{Cntrl}]", "_").trim();
        cleaned = cleaned.replaceAll("[. ]+$", "");
        cleaned = truncateUtf8Filename(cleaned, 255);
        cleaned = cleaned.replaceAll("[. ]+$", "");
        if (cleaned.isEmpty() || ".".equals(cleaned) || "..".equals(cleaned)) {
            return "download.bin";
        }
        return cleaned;
    }

    private static String truncateUtf8Filename(String name, int maxBytes) {
        if (name.getBytes(StandardCharsets.UTF_8).length <= maxBytes) {
            return name;
        }
        int dot = name.lastIndexOf('.');
        String stem = name;
        String ext = "";
        if (dot > 0 && dot < name.length() - 1) {
            String candidateExt = name.substring(dot);
            int extBytes = candidateExt.getBytes(StandardCharsets.UTF_8).length;
            if (extBytes < maxBytes && extBytes <= 32) {
                stem = name.substring(0, dot);
                ext = candidateExt;
            }
        }
        int stemBudget = maxBytes - ext.getBytes(StandardCharsets.UTF_8).length;
        StringBuilder sb = new StringBuilder();
        int used = 0;
        for (int i = 0; i < stem.length(); ) {
            int cp = stem.codePointAt(i);
            int charCount = Character.charCount(cp);
            String piece = stem.substring(i, i + charCount);
            int pieceBytes = piece.getBytes(StandardCharsets.UTF_8).length;
            if (used + pieceBytes > stemBudget) {
                break;
            }
            sb.append(piece);
            used += pieceBytes;
            i += charCount;
        }
        return sb.toString() + ext;
    }

    private static File uniqueFile(File dir, String name) {
        File f = new File(dir, name);
        if (!f.exists()) return f;
        int dot = name.lastIndexOf('.');
        String stem = (dot > 0 && dot < name.length() - 1) ? name.substring(0, dot) : name;
        String ext = (dot > 0 && dot < name.length() - 1) ? name.substring(dot) : "";
        int extBytes = ext.getBytes(StandardCharsets.UTF_8).length;
        if (extBytes > 32 || extBytes >= 240) {
            stem = name;
            ext = "";
            extBytes = 0;
        }
        for (int i = 2; i < 1000; i++) {
            String suffix = " (" + i + ")";
            int maxStemBytes = Math.max(1, 255 - extBytes - suffix.getBytes(StandardCharsets.UTF_8).length);
            String candidate = truncateUtf8Filename(stem, maxStemBytes) + suffix + ext;
            File next = new File(dir, candidate);
            if (!next.exists()) return next;
        }
        String tsSuffix = "_" + System.currentTimeMillis();
        int maxStemBytes = Math.max(1, 255 - extBytes - tsSuffix.getBytes(StandardCharsets.UTF_8).length);
        return new File(dir, truncateUtf8Filename(stem, maxStemBytes) + tsSuffix + ext);
    }
}
