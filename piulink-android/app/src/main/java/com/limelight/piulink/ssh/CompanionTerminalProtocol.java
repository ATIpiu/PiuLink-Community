package com.limelight.piulink.ssh;

import java.io.ByteArrayOutputStream;
import java.io.EOFException;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Base64;
import java.util.Collections;
import java.util.List;
import java.util.Locale;
import java.util.regex.Pattern;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/**
 * Wire protocol framing and JSON models for {@code piulink-terminal-v1} over paired mTLS.
 * Pure Java (no Android framework dependencies) so it can be thoroughly unit-tested on JVM.
 */
public final class CompanionTerminalProtocol {
    public static final String PROTOCOL = "piulink-terminal-v1";
    public static final int COMPANION_PORT = 48011;

    public static final byte FRAME_OUTPUT = 0x01;
    public static final byte FRAME_INPUT = 0x02;
    public static final byte FRAME_RESIZE = 0x03;
    public static final byte FRAME_PING = 0x04;
    public static final byte FRAME_PONG = 0x05;
    public static final byte FRAME_EXIT = 0x06;
    public static final byte FRAME_META = 0x07;

    public static final int MAX_FRAME_PAYLOAD = 4 * 1024 * 1024;
    public static final byte[] EMPTY_PAYLOAD = new byte[0];

    private static final Pattern ANSI_ESCAPE = Pattern.compile(
            "\u001B\\[[;?0-9]*[ -/]*[@-~]|\u001B\\][^\u0007\u001B]*(?:\u0007|\u001B\\\\)|\u001B[@-Z\\\\-_]");

    private CompanionTerminalProtocol() { }

    public static final class Frame {
        public final byte type;
        public final byte[] payload;

        public Frame(byte type, byte[] payload) {
            this.type = type;
            this.payload = payload == null ? EMPTY_PAYLOAD : payload;
        }
    }

    public static final class UpgradeRejectedException extends IOException {
        public final int statusCode;

        public UpgradeRejectedException(int statusCode, String message) {
            super(message);
            this.statusCode = statusCode;
        }
    }

    public static byte[] encodeFrame(byte type, byte[] payload) throws IOException {
        byte[] data = payload == null ? EMPTY_PAYLOAD : payload;
        if (data.length > MAX_FRAME_PAYLOAD) {
            throw new IOException("Frame payload too large: " + data.length);
        }
        byte[] frame = new byte[5 + data.length];
        frame[0] = type;
        frame[1] = (byte) ((data.length >>> 24) & 0xFF);
        frame[2] = (byte) ((data.length >>> 16) & 0xFF);
        frame[3] = (byte) ((data.length >>> 8) & 0xFF);
        frame[4] = (byte) (data.length & 0xFF);
        if (data.length > 0) {
            System.arraycopy(data, 0, frame, 5, data.length);
        }
        return frame;
    }

    public static void writeFrame(OutputStream out, byte type, byte[] payload) throws IOException {
        byte[] frame = encodeFrame(type, payload);
        out.write(frame);
        out.flush();
    }

    /**
     * Reads one binary frame `[1 byte type][4 bytes BE uint32 len][payload]`.
     * Returns {@code null} on a clean EOF before the first byte of a frame.
     */
    public static Frame readFrame(InputStream in) throws IOException {
        int first = in.read();
        if (first < 0) return null;
        byte[] lenBytes = new byte[4];
        readFully(in, lenBytes, 0, 4);
        long len = ((lenBytes[0] & 0xFFL) << 24)
                | ((lenBytes[1] & 0xFFL) << 16)
                | ((lenBytes[2] & 0xFFL) << 8)
                | (lenBytes[3] & 0xFFL);
        if (len > MAX_FRAME_PAYLOAD) {
            throw new IOException("Frame payload exceeds limit: " + len);
        }
        int length = (int) len;
        byte[] payload = length == 0 ? EMPTY_PAYLOAD : new byte[length];
        if (length > 0) {
            readFully(in, payload, 0, length);
        }
        return new Frame((byte) first, payload);
    }

    public static byte[] encodeResizePayload(int cols, int rows) {
        int c = Math.max(1, Math.min(65535, cols));
        int r = Math.max(1, Math.min(65535, rows));
        return new byte[] {
                (byte) ((c >>> 8) & 0xFF),
                (byte) (c & 0xFF),
                (byte) ((r >>> 8) & 0xFF),
                (byte) (r & 0xFF)
        };
    }

    public static int decodeExitCode(byte[] payload) throws IOException {
        if (payload == null || payload.length != 4) {
            throw new IOException("Invalid exit frame payload length");
        }
        return ((payload[0] & 0xFF) << 24)
                | ((payload[1] & 0xFF) << 16)
                | ((payload[2] & 0xFF) << 8)
                | (payload[3] & 0xFF);
    }

    public static byte[] buildUpgradeRequest(String sessionId, int cols, int rows, String hostHeader) throws IOException {
        if (sessionId == null || sessionId.isEmpty() || !sessionId.matches("[A-Za-z0-9._-]+")) {
            throw new IOException("Invalid session id");
        }
        if (hostHeader == null || hostHeader.isEmpty() || hostHeader.chars().anyMatch(c -> c <= 32 || c >= 127)) {
            throw new IOException("Invalid host header");
        }
        int safeCols = Math.max(2, Math.min(500, cols));
        int safeRows = Math.max(2, Math.min(300, rows));
        String request = "GET /v1/terminal/sessions/" + sessionId
                + "/attach?cols=" + safeCols + "&rows=" + safeRows + " HTTP/1.1\r\n"
                + "Host: " + hostHeader + "\r\n"
                + "Connection: Upgrade\r\n"
                + "Upgrade: " + PROTOCOL + "\r\n\r\n";
        return request.getBytes(StandardCharsets.US_ASCII);
    }

    public static void readUpgradeResponse(InputStream input) throws IOException {
        String statusLine = readHeaderLine(input);
        String[] parts = statusLine.split(" ", 3);
        if (parts.length < 2 || !parts[0].startsWith("HTTP/1.") || !parts[1].matches("[0-9]{3}")) {
            throw new IOException("Invalid terminal upgrade response: " + statusLine);
        }
        int code = Integer.parseInt(parts[1]);
        boolean upgraded = false;
        boolean connectionUpgrade = false;
        for (int i = 0; i < 32; i++) {
            String line = readHeaderLine(input);
            if (line.isEmpty()) {
                if (code != 101) {
                    throw new UpgradeRejectedException(code, "Terminal attach rejected (HTTP " + code + ")");
                }
                if (!upgraded || !connectionUpgrade) {
                    throw new IOException("Incomplete terminal upgrade headers");
                }
                return;
            }
            int colon = line.indexOf(':');
            if (colon < 1) throw new IOException("Malformed HTTP header");
            String key = line.substring(0, colon).trim();
            String value = line.substring(colon + 1).trim();
            if ("Upgrade".equalsIgnoreCase(key) && PROTOCOL.equalsIgnoreCase(value)) {
                upgraded = true;
            } else if ("Connection".equalsIgnoreCase(key)) {
                for (String token : value.split(",")) {
                    if ("Upgrade".equalsIgnoreCase(token.trim())) {
                        connectionUpgrade = true;
                    }
                }
            }
        }
        throw new IOException("Too many response headers");
    }

    private static String readHeaderLine(InputStream input) throws IOException {
        StringBuilder line = new StringBuilder();
        while (line.length() < 2048) {
            int b = input.read();
            if (b < 0) throw new EOFException("Unexpected EOF reading HTTP header");
            if (b == '\r') {
                int next = input.read();
                if (next != '\n') throw new IOException("Invalid CRLF in HTTP header");
                return line.toString();
            }
            if (b == '\n') {
                return line.toString();
            }
            if (b < 32 || b > 126) throw new IOException("Invalid header byte: " + b);
            line.append((char) b);
        }
        throw new IOException("HTTP header line too long");
    }

    private static void readFully(InputStream in, byte[] dst, int offset, int length) throws IOException {
        int remaining = length;
        int pos = offset;
        while (remaining > 0) {
            int read = in.read(dst, pos, remaining);
            if (read < 0) throw new EOFException("Unexpected EOF in terminal frame");
            pos += read;
            remaining -= read;
        }
    }

    public static byte[] buildCreateSessionBody(String mode, String shell, String title,
                                                int cols, int rows, boolean openLocalWindow) {
        try {
            JSONObject obj = new JSONObject();
            obj.put("mode", "admin".equalsIgnoreCase(mode) ? "admin" : "standard");
            obj.put("shell", shell == null || shell.trim().isEmpty() ? JSONObject.NULL : shell.trim());
            obj.put("title", title == null || title.trim().isEmpty() ? JSONObject.NULL : title.trim());
            obj.put("cols", Math.max(2, Math.min(500, cols)));
            obj.put("rows", Math.max(2, Math.min(300, rows)));
            obj.put("openLocalWindow", openLocalWindow);
            return obj.toString().getBytes(StandardCharsets.UTF_8);
        } catch (JSONException e) {
            throw new IllegalStateException(e);
        }
    }

    public static String parseErrorCode(String body) {
        if (body == null || body.trim().isEmpty()) return "";
        try {
            JSONObject obj = new JSONObject(body);
            String err = obj.optString("error", "");
            if (!err.isEmpty()) return err;
            String code = obj.optString("code", "");
            if (!code.isEmpty()) return code;
            return obj.optString("message", "");
        } catch (JSONException ignored) {
            return body.trim();
        }
    }

    public static String formatUserError(int statusCode, String body) {
        String code = parseErrorCode(body);
        if (statusCode == 403 && code.toLowerCase(Locale.ROOT).contains("admin_elevation_denied")) {
            return "电脑端未批准管理员权限请求（UAC 已拒绝或取消），请重试或改用标准模式。";
        }
        if (statusCode == 403) {
            return "电脑端拒绝了该终端请求，请确认设备已配对并重试。";
        }
        if (statusCode == 404) {
            return "未找到该终端会话，可能已被关闭或清理。";
        }
        if (statusCode == 410) {
            return "该终端会话已结束。";
        }
        if (!code.isEmpty()) {
            return "终端请求失败 (HTTP " + statusCode + "): " + code;
        }
        return "终端请求失败 (HTTP " + statusCode + ")";
    }

    public static String stripAnsi(String text) {
        if (text == null || text.isEmpty()) return "";
        return ANSI_ESCAPE.matcher(text).replaceAll("");
    }

    public static final class SessionInfo {
        public final String id;
        public final String shortId;
        public final String title;
        public final String shell;
        public final String mode;
        public final String status;
        public final int pid;
        public final int cols;
        public final int rows;
        public final String createdAtUtc;
        public final String lastActiveAtUtc;
        public final Integer exitCode;
        public final int attachedClients;
        public final boolean localWindowOpen;
        public final String preview;

        public SessionInfo(String id, String shortId, String title, String shell, String mode,
                           String status, int pid, int cols, int rows, String createdAtUtc,
                           String lastActiveAtUtc, Integer exitCode, int attachedClients,
                           boolean localWindowOpen, String preview) {
            this.id = id == null ? "" : id;
            this.shortId = (shortId == null || shortId.isEmpty())
                    ? (this.id.length() > 6 ? this.id.substring(0, 6) : this.id)
                    : shortId;
            this.title = title == null ? "" : title;
            this.shell = shell == null ? "" : shell;
            this.mode = "admin".equalsIgnoreCase(mode) ? "admin" : "standard";
            this.status = "live".equalsIgnoreCase(status) ? "live" : "exited";
            this.pid = pid;
            this.cols = cols;
            this.rows = rows;
            this.createdAtUtc = createdAtUtc == null ? "" : createdAtUtc;
            this.lastActiveAtUtc = lastActiveAtUtc == null ? "" : lastActiveAtUtc;
            this.exitCode = exitCode;
            this.attachedClients = attachedClients;
            this.localWindowOpen = localWindowOpen;
            this.preview = preview == null ? "" : preview;
        }

        public boolean isLive() {
            return "live".equalsIgnoreCase(status);
        }

        public boolean isAdmin() {
            return "admin".equalsIgnoreCase(mode);
        }

        public String modeBadge() {
            return isAdmin() ? "管理员" : "标准";
        }

        public String displayTitle() {
            if (!title.isEmpty()) return title;
            if (!shell.isEmpty()) return shell;
            return "远程终端";
        }

        public static SessionInfo fromJson(JSONObject obj) throws JSONException {
            Integer exitCode = obj.isNull("exitCode") ? null : obj.getInt("exitCode");
            return new SessionInfo(
                    obj.getString("id"),
                    obj.optString("shortId", ""),
                    obj.optString("title", ""),
                    obj.optString("shell", ""),
                    obj.optString("mode", "standard"),
                    obj.optString("status", "live"),
                    obj.optInt("pid", 0),
                    obj.optInt("cols", 80),
                    obj.optInt("rows", 24),
                    obj.optString("createdAtUtc", ""),
                    obj.optString("lastActiveAtUtc", ""),
                    exitCode,
                    obj.optInt("attachedClients", 0),
                    obj.optBoolean("localWindowOpen", false),
                    obj.optString("preview", "")
            );
        }

        public static SessionInfo parse(String json) throws JSONException {
            return fromJson(new JSONObject(json));
        }
    }

    public static final class SessionListResponse {
        public final String protocolVersion;
        public final String platform;
        public final String defaultShell;
        public final boolean supportsAdmin;
        public final List<SessionInfo> sessions;

        public SessionListResponse(String protocolVersion, String platform, String defaultShell,
                                   boolean supportsAdmin, List<SessionInfo> sessions) {
            this.protocolVersion = protocolVersion == null ? "" : protocolVersion;
            this.platform = platform == null ? "" : platform;
            this.defaultShell = defaultShell == null ? "" : defaultShell;
            this.supportsAdmin = supportsAdmin;
            this.sessions = Collections.unmodifiableList(new ArrayList<>(sessions));
        }

        public List<SessionInfo> liveSessions() {
            List<SessionInfo> out = new ArrayList<>();
            for (SessionInfo s : sessions) {
                if (s.isLive()) out.add(s);
            }
            return out;
        }

        public List<SessionInfo> historySessions() {
            List<SessionInfo> out = new ArrayList<>();
            for (SessionInfo s : sessions) {
                if (!s.isLive()) out.add(s);
            }
            return out;
        }

        public static SessionListResponse parse(String json) throws JSONException {
            JSONObject obj = new JSONObject(json);
            List<SessionInfo> list = new ArrayList<>();
            JSONArray array = obj.optJSONArray("sessions");
            if (array != null) {
                for (int i = 0; i < array.length(); i++) {
                    JSONObject item = array.optJSONObject(i);
                    if (item != null) list.add(SessionInfo.fromJson(item));
                }
            }
            return new SessionListResponse(
                    obj.optString("protocolVersion", "1"),
                    obj.optString("platform", ""),
                    obj.optString("defaultShell", ""),
                    obj.optBoolean("supportsAdmin", false),
                    list
            );
        }
    }

    public static final class TranscriptResponse {
        public final String id;
        public final String shortId;
        public final String status;
        public final String mode;
        public final Integer exitCode;
        public final String transcriptBase64;

        public TranscriptResponse(String id, String shortId, String status, String mode,
                                  Integer exitCode, String transcriptBase64) {
            this.id = id == null ? "" : id;
            this.shortId = shortId == null ? "" : shortId;
            this.status = status == null ? "" : status;
            this.mode = mode == null ? "standard" : mode;
            this.exitCode = exitCode;
            this.transcriptBase64 = transcriptBase64 == null ? "" : transcriptBase64;
        }

        public String decodeUtf8() {
            if (transcriptBase64.isEmpty()) return "";
            byte[] decoded = Base64.getDecoder().decode(transcriptBase64);
            return new String(decoded, StandardCharsets.UTF_8);
        }

        public static TranscriptResponse parse(String json) throws JSONException {
            JSONObject obj = new JSONObject(json);
            Integer exitCode = obj.isNull("exitCode") ? null : obj.getInt("exitCode");
            return new TranscriptResponse(
                    obj.optString("id", ""),
                    obj.optString("shortId", ""),
                    obj.optString("status", ""),
                    obj.optString("mode", "standard"),
                    exitCode,
                    obj.optString("transcriptBase64", "")
            );
        }
    }

    public static String readBoundedUtf8(InputStream input, int maxBytes) throws IOException {
        if (input == null) return "";
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        byte[] buffer = new byte[4096];
        int count;
        while ((count = input.read(buffer)) != -1) {
            if (bytes.size() + count > maxBytes) {
                throw new IOException("Response too large");
            }
            bytes.write(buffer, 0, count);
        }
        return new String(bytes.toByteArray(), StandardCharsets.UTF_8);
    }
}
