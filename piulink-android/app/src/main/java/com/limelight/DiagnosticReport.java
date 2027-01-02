package com.limelight;

import android.app.ActivityManager;
import android.app.ApplicationExitInfo;
import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.os.Build;
import android.util.AtomicFile;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.io.FileOutputStream;
import java.io.RandomAccessFile;
import java.net.Proxy;
import java.nio.charset.StandardCharsets;
import java.text.SimpleDateFormat;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.Set;
import java.util.TreeSet;
import java.util.Locale;
import java.util.TimeZone;
import java.util.concurrent.TimeUnit;
import java.util.regex.Pattern;

/** Constructs a report from selected diagnostics. Never serialize the original log record. */
public final class DiagnosticReport {
    private static final String URL = "https://47.93.41.226:8443/piulink/v1/diagnostics";
    private static final long MIN_VALID_TIMESTAMP = 946684800L;
    private static final long MAX_VALID_TIMESTAMP = 4102444800L;
    private static final int MAX_EVENTS = 96;
    private static final int MAX_PAYLOAD_BYTES = 32768;
    private static final int LEGACY_MAX_PAYLOAD_BYTES = 16384;
    private static final int MAX_DETAIL_LENGTH = 240;
    private static final Pattern VERSION = Pattern.compile("[0-9]{1,4}\\.[0-9]{1,4}\\.[0-9]{1,5}");
    private static final Pattern SYMBOL = Pattern.compile("[A-Za-z_$][A-Za-z0-9_.$]{0,158}");
    private static final Pattern SCRUB_URL = Pattern.compile("(?i)\\b(?:https?|piulink|rtsp|ws|wss)://[^\\s\"'<>]+");
    private static final Pattern SCRUB_JSON_SECRET = Pattern.compile("(?i)(\"(?:password|passwd|pwd|secret|token|permit|pin|authorization|bearer|invite|apikey|api_key)\"\\s*:\\s*\")(?:[^\"\\\\]|\\\\.)*\"");
    private static final Pattern SCRUB_SECRET = Pattern.compile("(?i)\\b(password|passwd|pwd|secret|token|permit|pin|authorization|bearer|invite|apikey|api_key)\\s*([:=])\\s*[^\\s,;\"'&]+");
    private static final Pattern SCRUB_BEARER = Pattern.compile("(?i)\\bBearer\\s+[A-Za-z0-9._~+/=-]{8,}");
    private static final Pattern SCRUB_IPV4 = Pattern.compile("\\b(?:\\d{1,3}\\.){3}\\d{1,3}(?::\\d{1,5})?\\b");
    private static final Pattern SCRUB_IPV6 = Pattern.compile("(?i)\\[?(?:[0-9a-f]{0,4}:){2,7}[0-9a-f]{0,4}(?:%[a-z0-9._-]+)?\\]?(?::\\d{1,5})?");
    private static final Pattern SCRUB_PATH = Pattern.compile("(?i)(?:[a-z]:[/\\\\]users[/\\\\]|/Users/|/home/|/data/user/\\d+/|/storage/emulated/\\d+/)[^\\s\"'<>]+");
    private static final Set<String> ALLOWED_EVENTS = new HashSet<>(Arrays.asList(
            "diag.snapshot", "diag.start",
            "stream.hud.detailed_log_started", "stream.hud.detailed_log_stopped", "stream.hud.detailed_stats",
            "legacy.debug", "legacy.error", "legacy.message", "legacy.severe", "legacy.warning",
            "p2p.connected", "p2p.ice_failed", "p2p.relay_fallback", "p2p.stun_failed",
            "pair.completed", "pair.failed", "pair.rejected", "pair.started",
            "stream.android.cursor_mode", "stream.android.decoder_recovery",
            "stream.android.hdr_mode", "stream.android.surface_state",
            "stream.android.video_format", "stream.android.video_resumed",
            "stream.android.video_stalled", "stream.android.video_transfer",
            "stream.decode_failed", "stream.encode_failed", "stream.ended",
            "stream.error", "stream.first_frame",
            "stream.start",
            "transfer.android.authorized", "transfer.android.batch_completed",
            "transfer.android.batch_failed", "transfer.android.batch_started",
            "transfer.android.cleanup_failed", "transfer.android.committed",
            "transfer.android.connected", "transfer.android.connecting",
            "transfer.android.listener_failed", "transfer.android.network_callback_failed",
            "transfer.android.notification_failed", "transfer.android.pair_attempt",
            "transfer.android.pair_completed", "transfer.android.pair_refresh_failed",
            "transfer.android.pair_started", "transfer.android.payload_sent",
            "transfer.android.payload_started", "transfer.android.receive_completed",
            "transfer.android.receive_failed", "transfer.android.receive_started",
            "transfer.android.receiver_start_failed", "transfer.android.send_completed",
            "transfer.android.send_failed", "transfer.android.send_started",
            "transfer.android.share_opened", "transfer.android.share_parse_failed",
            "transfer.android.storage_insert", "transfer.android.storage_open"
    ));
    private static final Set<String> ALLOWED_CONNECT_CODES = new HashSet<>(Arrays.asList(
            "connect.resolve", "connect.host", "connect.pair", "connect.signal",
            "connect.p2p", "connect.probe", "connect.rtsp", "connect.control",
            "connect.video", "connect.audio", "connect.input", "connect.stream",
            "connect.ended", "connect.auth", "connect.frame"
    ));
    private static final Set<String> ALLOWED_REASONS = new HashSet<>(Arrays.asList(
            "timeout", "dns", "refused", "tls", "unreachable",
            "rejected", "offline", "invalid", "protocol", "unknown",
            "cancelled", "permission", "busy", "unsupported", "codec",
            "display", "audio", "service", "nat", "proxy", "crash", "not_installed"
    ));
    static String sanitizeDetail(String raw) {
        if (raw == null || raw.isEmpty()) return null;
        String s = SCRUB_URL.matcher(raw).replaceAll("[url]");
        s = SCRUB_BEARER.matcher(s).replaceAll("Bearer [redacted]");
        s = SCRUB_JSON_SECRET.matcher(s).replaceAll("$1[redacted]\"");
        s = SCRUB_SECRET.matcher(s).replaceAll("$1$2[redacted]");
        s = SCRUB_PATH.matcher(s).replaceAll("[path]");
        s = SCRUB_IPV4.matcher(s).replaceAll("[ip]");
        s = SCRUB_IPV6.matcher(s).replaceAll("[ip]");
        StringBuilder out = new StringBuilder(Math.min(s.length(), MAX_DETAIL_LENGTH));
        boolean lastSpace = false;
        for (int i = 0; i < s.length() && out.length() < MAX_DETAIL_LENGTH; i++) {
            char c = s.charAt(i);
            if (Character.isWhitespace(c)) {
                if (!lastSpace && out.length() > 0) {
                    out.append(' ');
                    lastSpace = true;
                }
                continue;
            }
            if (Character.isISOControl(c)) continue;
            out.append(c);
            lastSpace = false;
        }
        String res = out.toString().trim();
        return res.isEmpty() ? null : res;
    }
    private static boolean isValidTimestamp(long time) {
        return time >= MIN_VALID_TIMESTAMP && time <= MAX_VALID_TIMESTAMP;
    }
    private static String normalizeReason(String reason) {
        return reason != null && ALLOWED_REASONS.contains(reason) ? reason : "unknown";
    }
    private static AtomicFile crashFile(Context ctx) {
        return new AtomicFile(new File(ctx.getNoBackupFilesDir(), "diagnostic-crash.json"));
    }

    public static void install(Context ctx) {
        Thread.UncaughtExceptionHandler original = Thread.getDefaultUncaughtExceptionHandler();
        Thread.setDefaultUncaughtExceptionHandler((thread, error) -> {
            try { saveCrash(ctx, error); } catch (Throwable ignored) { }
            finally {
                if (original != null) original.uncaughtException(thread, error);
                else android.os.Process.killProcess(android.os.Process.myPid());
            }
        });
    }

    private static JSONObject entry(long time, String code) throws Exception {
        return new JSONObject().put("time", time).put("code", code);
    }

    public static void playbackEvent(String code, String message, int value) {
        LimeLog.infoEvent(code, "stream", message, null, LimeLog.fields("state", value));
    }

    private static Integer playbackState(String code, JSONObject fields) {
        if (fields == null || !(fields.opt("state") instanceof Integer)) return null;
        int value = fields.optInt("state");
        boolean valid = switch (code) {
            case "stream.android.video_format" -> value > 0 && value <= 0xffff;
            case "stream.android.video_transfer" -> value >= 0 && value <= 7;
            case "stream.android.decoder_recovery" -> value >= 1 && value <= 4;
            case "stream.android.cursor_mode" -> value >= 0 && value <= 2;
            case "stream.android.hdr_mode", "stream.android.surface_state" -> value == 0 || value == 1;
            default -> false;
        };
        return valid ? value : null;
    }

    private static synchronized void saveCrash(Context ctx, Throwable error) throws Exception {
        long time = System.currentTimeMillis() / 1000;
        JSONArray rows = new JSONArray();
        for (int cause = 0; error != null && cause < 3; cause++, error = error.getCause()) {
            JSONObject type = entry(time, "crash.exception").put("build", BuildConfig.VERSION_NAME);
            String name = error.getClass().getName();
            if (SYMBOL.matcher(name).matches()) type.put("symbol", name);
            rows.put(type);
            StackTraceElement[] frames = error.getStackTrace();
            for (int i = 0; i < Math.min(10, frames.length); i++) {
                StackTraceElement frame = frames[i];
                String symbol = frame.getClassName() + "." + frame.getMethodName();
                if (SYMBOL.matcher(symbol).matches())
                    rows.put(entry(time, "crash.frame").put("symbol", symbol)
                            .put("value", Math.max(0, Math.min(1000000, frame.getLineNumber()))));
            }
        }
        AtomicFile file = crashFile(ctx);
        FileOutputStream out = file.startWrite();
        try {
            out.write(rows.toString().getBytes(StandardCharsets.UTF_8));
            file.finishWrite(out);
        } catch (Throwable e) { file.failWrite(out); throw e; }
    }

    private static boolean isPriorityEvent(JSONObject event) {
        if (event == null) return false;
        String level = event.optString("level", "");
        if ("error".equals(level) || "warning".equals(level)) return true;
        String code = event.optString("code", "");
        if ("transfer.android.pair_refresh_failed".equals(code) && "info".equals(level)) return false;
        return "diag.snapshot".equals(code)
                || code.startsWith("connect.")
                || code.startsWith("crash.")
                || code.startsWith("exit.")
                || code.endsWith(".error")
                || code.endsWith("_failed")
                || code.endsWith(".failed")
                || code.endsWith("_unhandled")
                || "pair.rejected".equals(code)
                || "legacy.severe".equals(code)
                || "legacy.error".equals(code)
                || "legacy.warning".equals(code)
                || "stream.android.video_stalled".equals(code);
    }

    private static void removeLowestPriority(JSONArray rows) {
        for (int i = 0; i < rows.length(); i++) {
            if (!isPriorityEvent(rows.optJSONObject(i))) {
                rows.remove(i);
                return;
            }
        }
        if (rows.length() > 0) rows.remove(0);
    }

    static void recentEvents(File[] files, JSONArray rows) throws Exception {
        SimpleDateFormat iso = new SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ss.SSS'Z'", Locale.US);
        iso.setTimeZone(TimeZone.getTimeZone("UTC"));
        ArrayList<JSONObject> recent = new ArrayList<>();
        // Keep the most recent priority (ERROR/WARN/failure) events and meaningful milestones
        // even after discovery emits a burst of routine info messages.
        LinkedHashMap<String, Integer> milestones = new LinkedHashMap<>();
        ArrayList<Integer> priorityIndices = new ArrayList<>();
        for (int i = Math.max(0, files.length - 2); i < files.length; i++) {
            if (!files[i].getName().matches("piulink-android-[0-9]{8}-[0-9]+\\.jsonl")) continue;
            try (RandomAccessFile file = new RandomAccessFile(files[i], "r")) {
                // Preserve room for disconnects before a burst of telemetry.
                int size = (int)Math.min(file.length(), 256 * 1024);
                long start = file.length() - size;
                file.seek(start);
                byte[] tail = new byte[size];
                file.readFully(tail);
                String[] lines = new String(tail, StandardCharsets.UTF_8).split("\n");
                for (int n = start == 0 ? 0 : 1; n < lines.length; n++) {
                    try {
                        JSONObject local = new JSONObject(lines[n]);
                        String code = local.getString("event");
                        if (!ALLOWED_EVENTS.contains(code)) continue;
                        long ts = iso.parse(local.getString("ts")).getTime() / 1000;
                        if (!isValidTimestamp(ts)) continue;
                        if (!code.startsWith("legacy.") || code.equals("legacy.severe")
                                || code.equals("legacy.error") || code.equals("legacy.warning")) {
                            milestones.remove(code);
                            milestones.put(code, recent.size());
                        }
                        JSONObject event = entry(ts, code);
                        String rawLevel = local.optString("level", "");
                        if ("ERROR".equalsIgnoreCase(rawLevel) || "SEVERE".equalsIgnoreCase(rawLevel) || "ERR".equalsIgnoreCase(rawLevel)) {
                            event.put("level", "error");
                        } else if ("WARN".equalsIgnoreCase(rawLevel) || "WARNING".equalsIgnoreCase(rawLevel)) {
                            event.put("level", "warning");
                        } else if ("DEBUG".equalsIgnoreCase(rawLevel)) {
                            event.put("level", "debug");
                        } else if ("INFO".equalsIgnoreCase(rawLevel)) {
                            event.put("level", "info");
                        }
                        if (code.equals("stream.android.video_stalled")) {
                            JSONObject fields = local.optJSONObject("fields");
                            if (fields != null && fields.opt("receive_stalled") instanceof Boolean &&
                                    fields.opt("render_stalled") instanceof Boolean) {
                                // Bit 0 is receive/decode input; bit 1 is rendering.
                                int stall = (fields.optBoolean("receive_stalled") ? 1 : 0) |
                                        (fields.optBoolean("render_stalled") ? 2 : 0);
                                if (stall != 0) event.put("value", stall);
                            }
                        } else {
                            Integer state = playbackState(code, local.optJSONObject("fields"));
                            if (state != null) event.put("value", state);
                        }
                        {
                            StringBuilder detailBuf = new StringBuilder();
                            String mod = local.optString("module", "").trim();
                            if (!mod.isEmpty() && !"legacy".equals(mod)) {
                                detailBuf.append('[').append(mod).append("] ");
                            }
                            String msg = local.optString("message", "").trim();
                            if (!msg.isEmpty()) detailBuf.append(msg);
                            JSONObject exc = local.optJSONObject("exception");
                            if (exc != null) {
                                String excType = exc.optString("type", "").trim();
                                if (!excType.isEmpty() && SYMBOL.matcher(excType).matches()
                                        && ("legacy.error".equals(code) || "legacy.severe".equals(code)
                                        || "legacy.warning".equals(code) || code.endsWith("_failed")
                                        || code.endsWith(".failed") || code.startsWith("stream."))) {
                                    event.put("symbol", excType);
                                }
                                String excMsg = exc.optString("message", "").trim();
                                if (!excMsg.isEmpty()) {
                                    if (detailBuf.length() > 0) detailBuf.append(" ex=");
                                    detailBuf.append(excMsg);
                                }
                            }
                            String cleanDetail = sanitizeDetail(detailBuf.toString());
                            if (cleanDetail != null) event.put("detail", cleanDetail);
                        }
                        if (isPriorityEvent(event)) {
                            priorityIndices.add(recent.size());
                        }
                        recent.add(event);
                    } catch (Exception ignored) { /* A partial line may be visible during rotation. */ }
                }
            } catch (java.io.FileNotFoundException ignored) { }
        }
        TreeSet<Integer> selected = new TreeSet<>();
        int maxRecent = 72;
        // 1) Reserve up to 44 newest ERROR/WARN/failure events first.
        for (int i = priorityIndices.size() - 1; i >= 0 && selected.size() < 44; i--) {
            selected.add(priorityIndices.get(i));
        }
        // 2) Add meaningful milestones up to 56 total.
        ArrayList<Integer> milestoneList = new ArrayList<>(milestones.values());
        for (int i = milestoneList.size() - 1; i >= 0 && selected.size() < 56; i--) {
            selected.add(milestoneList.get(i));
        }
        // 3) Fill remaining slots up to 72 with up to 16 newest INFO/DEBUG context events.
        int routineAdded = 0;
        int hudAdded = 0;
        for (int i = recent.size() - 1; i >= 0 && selected.size() < maxRecent; i--) {
            if (selected.contains(i)) continue;
            String c = recent.get(i).optString("code", "");
            if ("stream.hud.detailed_stats".equals(c) && ++hudAdded > 3) continue;
            if ("legacy.message".equals(c)) {
                if (routineAdded >= 16) continue;
                routineAdded++;
            }
            selected.add(i);
        }
        for (int index : selected) rows.put(recent.get(index));
    }

    public static String connectionReason(Throwable failure) {
        boolean sawTls = false;
        for (Throwable cause = failure; cause != null; cause = cause.getCause()) {
            if (cause instanceof com.limelight.nvstream.http.HostHttpResponseException) {
                int code = ((com.limelight.nvstream.http.HostHttpResponseException) cause).getErrorCode();
                if (code == 401 || code == 403) return "rejected";
                if (code == 404) return "offline";
                return "protocol";
            }
            if (cause instanceof java.net.SocketTimeoutException) return "timeout";
            if (cause instanceof java.net.UnknownHostException) return "dns";
            if (cause instanceof javax.net.ssl.SSLException) {
                sawTls = true;
                continue;
            }
            if (cause instanceof java.net.SocketException || cause instanceof java.io.EOFException)
                return "unreachable";
            if (cause instanceof java.io.FileNotFoundException) return "offline";
            if (cause instanceof java.net.ProtocolException || cause instanceof org.json.JSONException ||
                    cause instanceof org.xmlpull.v1.XmlPullParserException) return "protocol";
        }
        if (sawTls) return "tls";
        if (failure instanceof com.limelight.computers.DirectInviteTunnel.PunchUnsuccessful) {
            for (Throwable cause = failure.getCause(); cause != null; cause = cause.getCause()) {
                String mapped = tunnelMessageReason(cause.getMessage());
                if (mapped != null) return mapped;
            }
        }
        return "unknown";
    }

    private static String tunnelMessageReason(String message) {
        if (message == null || message.isEmpty()) return null;
        String lower = message.toLowerCase(Locale.ROOT);
        if (lower.contains("timed out") || lower.contains("timeout")) return "timeout";
        if (lower.contains("cancelled") || lower.contains("canceled")) return "unknown";
        if (lower.contains("http 404") || lower.contains("offline")) return "offline";
        if (lower.contains("authentication failed") || lower.contains("http 401") || lower.contains("http 403")
                || lower.contains("rejected") || lower.contains("signature") || lower.contains("ticket"))
            return "rejected";
        if (lower.contains("dns") || lower.contains("unknown host")) return "dns";
        if (lower.contains("tls") || lower.contains("ssl") || lower.contains("certificate")) return "tls";
        if (lower.contains("no direct udp candidates") || lower.contains("no usable remote udp candidates")
                || lower.contains("ice signaling unavailable") || lower.contains("direct ice checks failed")
                || lower.contains("start forwarders") || lower.contains("address already in use")
                || lower.contains("unreachable") || lower.contains("network") || lower.contains("bind socket"))
            return "unreachable";
        if (lower.contains("invalid") || lower.contains("http ") || lower.contains("protocol")) return "protocol";
        return null;
    }

    // Keep the last eight failures separately so routine polling cannot bury a failed attempt.
    public static synchronized void connection(Context ctx, String stage, String reason, int value) {
        connection(ctx, stage, reason, value, null, null);
    }

    public static synchronized void connection(Context ctx, String stage, String reason, int value, Throwable failure) {
        String sym = failure != null ? failure.getClass().getSimpleName() : null;
        String msg = failure != null ? failure.getMessage() : null;
        if ((msg == null || msg.isEmpty()) && failure != null && failure.getCause() != null) {
            msg = failure.getCause().getClass().getSimpleName() + ": " + failure.getCause().getMessage();
        }
        connection(ctx, stage, reason, value, sym, msg);
    }

    public static synchronized void connection(Context ctx, String stage, String reason, int value, String symbol, String detail) {
        try {
            String code = "connect." + stage;
            if (!ALLOWED_CONNECT_CODES.contains(code)) return;
            android.content.SharedPreferences prefs = ctx.getSharedPreferences("diagnostic-connections", Context.MODE_PRIVATE);
            JSONArray rows = new JSONArray(prefs.getString("recent", "[]"));
            while (rows.length() >= 12) rows.remove(0);
            JSONObject ev = entry(System.currentTimeMillis()/1000, code)
                    .put("level", "error")
                    .put("reason", normalizeReason(reason))
                    .put("value", value);
            if (symbol != null && SYMBOL.matcher(symbol).matches()) ev.put("symbol", symbol);
            String cleanDetail = sanitizeDetail(detail);
            if (cleanDetail != null) ev.put("detail", cleanDetail);
            rows.put(ev);
            prefs.edit().putString("recent", rows.toString()).apply();
        } catch (Exception ignored) { }
    }

    static String streamStage(String stage) {
        String name = stage == null ? "" : stage.toLowerCase(Locale.ROOT);
        if (name.contains("rtsp")) return "rtsp";
        if (name.contains("video")) return "video";
        if (name.contains("audio")) return "audio";
        if (name.contains("control")) return "control";
        if (name.contains("input")) return "input";
        if (name.contains("resolution")) return "resolve";
        return "stream";
    }

    static String streamReason(int errorCode) {
        switch (errorCode) {
            case -508:
            case -408:
            case -110:
                return "timeout";
            case -501:
            case -502:
            case -100:
            case -101:
            case -111:
            case -1:
                return "unreachable";
            default:
                return "protocol";
        }
    }

    public static final int MAX_DESCRIPTION_LENGTH = 500;

    private static String deviceSummary() {
        String abi = (Build.SUPPORTED_ABIS != null && Build.SUPPORTED_ABIS.length > 0)
                ? Build.SUPPORTED_ABIS[0] : "unknown";
        String raw = "[env: Android " + Build.VERSION.RELEASE + " (SDK " + Build.VERSION.SDK_INT + ") | "
                + Build.MANUFACTURER + " " + Build.MODEL + " | " + abi + "]";
        StringBuilder clean = new StringBuilder(Math.min(raw.length(), 140));
        for (int i = 0; i < raw.length() && clean.length() < 140; i++) {
            char c = raw.charAt(i);
            if (!Character.isISOControl(c)) clean.append(c);
        }
        return clean.toString();
    }

    private static String attachDeviceSummary(String userDescription) {
        String env = deviceSummary();
        if (userDescription == null || userDescription.isEmpty()) return env;
        int budget = MAX_DESCRIPTION_LENGTH - env.length() - 1;
        if (budget <= 0) return env;
        String trimmed = userDescription.length() <= budget ? userDescription : userDescription.substring(0, budget);
        return trimmed + "\n" + env;
    }

    static JSONObject buildReport(String versionName, String description, JSONArray rows) throws Exception {
        String normalizedVersion = (versionName != null && VERSION.matcher(versionName).matches())
                ? versionName : "0.0.0";
        String cleaned = description == null ? "" : description.replace("\r\n", "\n").replace('\r', '\n').trim();
        if (cleaned.length() > MAX_DESCRIPTION_LENGTH ||
                cleaned.chars().anyMatch(c -> Character.isISOControl(c) && c != '\n' && c != '\t')) {
            throw new IllegalArgumentException("Invalid diagnostic description");
        }
        String finalDescription = attachDeviceSummary(cleaned);
        while (rows.length() > MAX_EVENTS) removeLowestPriority(rows);
        if (rows.length() == 0) throw new java.io.IOException("没有可上传的日志");
        JSONObject report = new JSONObject().put("schema", 1).put("platform", "android")
                .put("version", normalizedVersion).put("events", rows);
        if (!finalDescription.isEmpty()) report.put("description", finalDescription);
        while (rows.length() > 1 && report.toString().getBytes(StandardCharsets.UTF_8).length > MAX_PAYLOAD_BYTES) {
            removeLowestPriority(rows);
        }
        return report;
    }

    static void appendSanitizedConnections(JSONArray stored, JSONArray rows) {
        if (stored == null) return;
        int start = Math.max(0, stored.length() - 12);
        for (int i = start; i < stored.length(); i++) {
            JSONObject item = stored.optJSONObject(i);
            if (item == null) continue;
            String code = item.optString("code", "");
            long time = item.optLong("time", 0);
            if (!ALLOWED_CONNECT_CODES.contains(code) || !isValidTimestamp(time)) continue;
            try {
                JSONObject clean = entry(time, code)
                        .put("level", "error")
                        .put("reason", normalizeReason(item.optString("reason", "")));
                if (item.has("value") && item.opt("value") instanceof Number) {
                    clean.put("value", item.optInt("value"));
                }
                String sym = item.optString("symbol", "");
                if (!sym.isEmpty() && SYMBOL.matcher(sym).matches()) {
                    clean.put("symbol", sym);
                }
                String cleanDetail = sanitizeDetail(item.optString("detail", ""));
                if (cleanDetail != null) {
                    clean.put("detail", cleanDetail);
                }
                rows.put(clean);
            } catch (Exception ignored) { }
        }
    }

    private static void appendSanitizedCrash(JSONArray crash, JSONArray rows) {
        if (crash == null) return;
        int added = 0;
        for (int i = 0; i < crash.length() && added < 33; i++) {
            JSONObject item = crash.optJSONObject(i);
            if (item == null) continue;
            String code = item.optString("code", "");
            long time = item.optLong("time", 0);
            if ((!"crash.exception".equals(code) && !"crash.frame".equals(code)) || !isValidTimestamp(time)) continue;
            String sym = item.optString("symbol", "");
            if (!sym.isEmpty() && !SYMBOL.matcher(sym).matches()) continue;
            String build = item.optString("build", "");
            if (!build.isEmpty() && !VERSION.matcher(build).matches()) build = "";
            try {
                JSONObject clean = entry(time, code);
                if (!sym.isEmpty()) clean.put("symbol", sym);
                if (!build.isEmpty()) clean.put("build", build);
                if (item.has("value") && item.opt("value") instanceof Number) {
                    int v = item.optInt("value");
                    if (v >= 0 && v <= 1000000) clean.put("value", v);
                }
                rows.put(clean);
                added++;
            } catch (Exception ignored) { }
        }
    }

    private static String networkSummary(Context ctx) {
        try {
            ConnectivityManager cm = (ConnectivityManager) ctx.getSystemService(Context.CONNECTIVITY_SERVICE);
            if (cm == null) return "unknown";
            Network active = cm.getActiveNetwork();
            if (active == null) return "none";
            NetworkCapabilities caps = cm.getNetworkCapabilities(active);
            if (caps == null) return "unknown";
            ArrayList<String> tags = new ArrayList<>();
            if (caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) tags.add("wifi");
            if (caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)) tags.add("cellular");
            if (caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)) tags.add("ethernet");
            if (caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) tags.add("vpn");
            return tags.isEmpty() ? "other" : String.join("+", tags);
        } catch (Throwable ignored) {
            return "unknown";
        }
    }

    public static String upload(Context ctx, String description) throws Exception {
        JSONArray rows = new JSONArray();
        recentEvents(LimeLog.getLogFiles(ctx), rows);
        try {
            JSONArray failures = new JSONArray(ctx.getSharedPreferences("diagnostic-connections", Context.MODE_PRIVATE)
                    .getString("recent", "[]"));
            appendSanitizedConnections(failures, rows);
        } catch (Exception ignored) { }
        AtomicFile file = crashFile(ctx);
        if (file.getBaseFile().exists() && file.getBaseFile().length() <= 24000) {
            try {
                JSONArray crash = new JSONArray(new String(file.readFully(), StandardCharsets.UTF_8));
                appendSanitizedCrash(crash, rows);
            } catch (Exception ignored) { }
        }
        if (Build.VERSION.SDK_INT >= 30) {
            ActivityManager manager = (ActivityManager)ctx.getSystemService(Context.ACTIVITY_SERVICE);
            boolean readNative = false;
            for (ApplicationExitInfo exit : manager.getHistoricalProcessExitReasons(ctx.getPackageName(), 0, 8)) {
                String code;
                switch (exit.getReason()) {
                    case ApplicationExitInfo.REASON_ANR: code = "exit.anr"; break;
                    case ApplicationExitInfo.REASON_CRASH: code = "exit.crash"; break;
                    case ApplicationExitInfo.REASON_CRASH_NATIVE: code = "exit.native"; break;
                    case ApplicationExitInfo.REASON_LOW_MEMORY: code = "exit.memory"; break;
                    default: continue;
                }
                long time = exit.getTimestamp()/1000;
                if (!isValidTimestamp(time)) continue;
                rows.put(entry(time, code).put("value", Math.max(0, Math.min(255, exit.getStatus()))));
                if ("exit.native".equals(code) && Build.VERSION.SDK_INT >= 31 && !readNative) {
                    readNative = true;
                    try (java.io.InputStream trace = exit.getTraceInputStream()) {
                        NativeCrashFrames.append(trace, time, rows);
                    } catch (Exception ignored) { /* Some devices retain only the reason. */ }
                }
            }
        }
        int priorityCount = 0;
        String lastErr = "none";
        for (int i = 0; i < rows.length(); i++) {
            JSONObject ev = rows.optJSONObject(i);
            if (ev != null && isPriorityEvent(ev)) {
                priorityCount++;
                StringBuilder sb = new StringBuilder(ev.optString("code", ""));
                String r = ev.optString("reason", "");
                if (!r.isEmpty()) sb.append(" reason=").append(r);
                String d = ev.optString("detail", "");
                if (!d.isEmpty()) sb.append(" ").append(d.length() > 100 ? d.substring(0, 100) : d);
                lastErr = sb.toString();
            }
        }
        long nowSec = System.currentTimeMillis() / 1000;
        if (isValidTimestamp(nowSec)) {
            JSONObject snap = entry(nowSec, "diag.snapshot").put("level", "info");
            String snapDetail = sanitizeDetail("net=" + networkSummary(ctx)
                    + " events=" + rows.length() + " priority=" + priorityCount
                    + " last_err=(" + lastErr + ")");
            if (snapDetail != null) snap.put("detail", snapDetail);
            rows.put(snap);
        }
        JSONObject report = buildReport(BuildConfig.VERSION_NAME, description, rows);
        String receiptId = uploadReport(URL, report);
        triggerJointHostUploadAsync(ctx, receiptId);
        return receiptId;
    }

    /**
     * Joint diagnostic upload: if any paired host is online and reachable via Companion mTLS,
     * send a lightweight `POST /v1/diagnostics/upload` signal carrying the same correlationId
     * so both client and host diagnostics are uploaded together.
     */
    static java.util.Set<com.limelight.nvstream.http.ComputerDetails.AddressTuple> diagnosticRoutes(
            com.limelight.nvstream.http.ComputerDetails pc,
            com.limelight.nvstream.http.ComputerDetails.AddressTuple tunnel) {
        java.util.Set<com.limelight.nvstream.http.ComputerDetails.AddressTuple> routes = new java.util.LinkedHashSet<>();
        for (com.limelight.nvstream.http.ComputerDetails.AddressTuple route :
                new com.limelight.nvstream.http.ComputerDetails.AddressTuple[] {
                        tunnel, pc.activeAddress, pc.localAddress, pc.manualAddress,
                        pc.remoteAddress, pc.ipv6Address }) {
            if (route == null || route.address == null || route.address.trim().isEmpty()
                    || route.port <= 0 || route.port > 65535) continue;
            if (route != tunnel && com.limelight.nvstream.http.ComputerDetails.isLoopbackAddress(route.address)) continue;
            String clean = com.limelight.utils.NetHelper.stripIpv6Zone(route.address);
            if (!clean.isEmpty()) routes.add(new com.limelight.nvstream.http.ComputerDetails.AddressTuple(clean, route.port));
        }
        return routes;
    }

    interface DiagnosticTransport {
        JSONObject request(JSONObject rpc) throws Exception;
    }

    static boolean signalDiagnosticHost(String address, int port, byte[] pin, String receiptId,
            long remainingMs, DiagnosticTransport transport) {
        if (remainingMs < 2000 || pin == null || pin.length == 0 || port < 1 || port > 65535
                || receiptId == null || receiptId.isEmpty()) return false;
        try {
            JSONObject body = new JSONObject()
                    .put("correlationId", receiptId).put("clientPlatform", "android")
                    .put("clientReportId", receiptId).put("reason", "user_diagnostic_upload");
            JSONObject rpc = new JSONObject()
                    .put("host", address).put("port", port).put("method", "POST")
                    .put("path", "/v1/diagnostics/upload").put("body", body.toString())
                    .put("timeoutMs", Math.min(4000, remainingMs))
                    .put("contentType", "application/json")
                    .put("serverCertDerB64", android.util.Base64.encodeToString(pin, android.util.Base64.NO_WRAP));
            JSONObject reply = transport.request(rpc);
            if (reply.optInt("status", 0) != 200) return false;
            JSONObject ack = new JSONObject(reply.getString("body"));
            return ack.optBoolean("accepted", false) && receiptId.equals(ack.optString("correlationId"))
                    && (!ack.has("ok") || ack.optBoolean("ok", false));
        } catch (Exception ignored) {
            return false;
        }
    }

    private static void triggerJointHostUploadAsync(Context ctx, String receiptId) {
        if (ctx == null || receiptId == null || receiptId.isEmpty()) return;
        final Context appCtx = ctx.getApplicationContext();
        final long deadline = android.os.SystemClock.elapsedRealtime() + 20000;
        android.os.Handler ui = new android.os.Handler(android.os.Looper.getMainLooper());
        java.util.concurrent.atomic.AtomicBoolean delivered = new java.util.concurrent.atomic.AtomicBoolean();
        java.util.function.IntConsumer notify = message -> {
            if (delivered.compareAndSet(false, true))
                android.widget.Toast.makeText(appCtx, message, android.widget.Toast.LENGTH_LONG).show();
        };
        Runnable timeout = () -> notify.accept(R.string.joint_upload_failed);
        ui.postDelayed(timeout, 20000);
        Thread t = new Thread(() -> {
            com.limelight.computers.ComputerDatabaseManager db = null;
            int result = R.string.joint_upload_offline;
            try {
                db = new com.limelight.computers.ComputerDatabaseManager(appCtx);
                hostLoop: for (com.limelight.nvstream.http.ComputerDetails pc : db.getAllComputers()) {
                    if (pc == null || pc.serverCert == null) continue;
                    com.limelight.nvstream.http.ComputerDetails.AddressTuple tunnel =
                            com.limelight.computers.DirectInviteTunnel.preferred(appCtx, pc.uuid);
                    for (com.limelight.nvstream.http.ComputerDetails.AddressTuple route : diagnosticRoutes(pc, tunnel)) {
                        result = R.string.joint_upload_failed;
                        long remaining = deadline - android.os.SystemClock.elapsedRealtime();
                        if (remaining < 2000 || delivered.get()) break hostLoop;
                        int port = com.limelight.piulink.access.DeviceAccessFlow.companionPort(
                                appCtx, pc.uuid, route.address, route.port);
                        if (signalDiagnosticHost(route.address, port, pc.serverCert.getEncoded(), receiptId,
                                remaining, rpc -> com.limelight.piulink.PiuLinkRustBridge.invoke("companionHttpsRequest", rpc))) {
                            result = R.string.joint_upload_sent;
                            break hostLoop;
                        }
                    }
                }
            } catch (Exception ignored) {
                result = R.string.joint_upload_failed;
            } finally {
                final int message = result;
                ui.post(() -> {
                    ui.removeCallbacks(timeout);
                    notify.accept(message);
                });
                if (db != null) {
                    try { db.close(); } catch (Exception ignored) { }
                }
            }
        }, "PiuLink-JointDiagUpload");
        t.setDaemon(true);
        t.start();
    }

    private static final class LegacyFallbackRequiredException extends java.io.IOException {
        LegacyFallbackRequiredException(String detail) {
            super(detail != null && !detail.isEmpty()
                    ? "服务器未确认接收（HTTP 400：" + detail + "）"
                    : "服务器未确认接收（HTTP 400）");
        }
    }

    static JSONObject toLegacyReport(JSONObject report) throws Exception {
        JSONObject legacy = new JSONObject(report.toString());
        JSONArray events = legacy.optJSONArray("events");
        if (events != null) {
            for (int i = 0; i < events.length(); i++) {
                JSONObject ev = events.optJSONObject(i);
                if (ev != null) ev.remove("detail");
            }
            while (events.length() > 1
                    && legacy.toString().getBytes(StandardCharsets.UTF_8).length > LEGACY_MAX_PAYLOAD_BYTES) {
                removeLowestPriority(events);
            }
        }
        return legacy;
    }

    static String uploadReport(String endpoint, JSONObject report) throws Exception {
        byte[] payload = report.toString().getBytes(StandardCharsets.UTF_8);
        if (payload.length > MAX_PAYLOAD_BYTES) throw new java.io.IOException("诊断摘要超出大小限制");
        try {
            return executeUpload(endpoint, payload);
        } catch (LegacyFallbackRequiredException ex) {
            JSONObject legacyReport = toLegacyReport(report);
            byte[] legacyPayload = legacyReport.toString().getBytes(StandardCharsets.UTF_8);
            if (legacyPayload.length > LEGACY_MAX_PAYLOAD_BYTES) {
                throw new java.io.IOException("诊断摘要超出大小限制");
            }
            try {
                return executeUpload(endpoint, legacyPayload);
            } catch (LegacyFallbackRequiredException legacyEx) {
                throw new java.io.IOException(legacyEx.getMessage(), legacyEx);
            }
        }
    }

    private static String executeUpload(String endpoint, byte[] payload) throws java.io.IOException {
        try {
            org.json.JSONObject rpc = new org.json.JSONObject();
            rpc.put("url", endpoint);
            rpc.put("method", "POST");
            rpc.put("contentType", "application/json");
            rpc.put("body", new String(payload, StandardCharsets.UTF_8));
            rpc.put("timeoutMs", 15000);
            rpc.put("followRedirects", false);
            String raw = com.limelight.piulink.PiuLinkRustBridge.invoke("publicHttpsRequest", rpc.toString());
            org.json.JSONObject resp = new org.json.JSONObject(raw);
            if (!resp.optBoolean("ok", false)) {
                throw new java.io.IOException(resp.optString("error", "Rust diagnostic upload failed"));
            }
            org.json.JSONObject data = resp.optJSONObject("data");
            int code = data != null ? data.optInt("status", 0) : 0;
            String body = data != null ? data.optString("body", "") : "";
            if (code == 400 || (code == 413 && payload.length > LEGACY_MAX_PAYLOAD_BYTES)) {
                String detail = body.trim();
                if (detail.length() > 200) detail = detail.substring(0, 200);
                throw new LegacyFallbackRequiredException(detail);
            }
            if (code == 429) throw new java.io.IOException("提交过于频繁，请稍后再试");
            if (code != 201) throw new java.io.IOException("服务器未确认接收（HTTP " + code + "）");
            String id = body.length() >= 20 ? body.substring(0, 20) : body.trim();
            if (!id.matches("[a-f0-9]{20}")) throw new java.io.IOException("报告编号无效");
            return id;
        } catch (java.io.IOException ioEx) {
            throw ioEx;
        } catch (Exception e) {
            throw new java.io.IOException(e.getMessage(), e);
        }
    }
}
