package com.limelight;

import org.json.JSONArray;
import org.json.JSONObject;
import org.junit.Rule;
import org.junit.Test;
import org.junit.rules.TemporaryFolder;

import java.io.File;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.List;

import static org.junit.Assert.*;

public class DiagnosticReportTest {
    @Rule public TemporaryFolder logs = new TemporaryFolder();

    private static String line(String code, int second) throws Exception {
        return new JSONObject()
                .put("ts", String.format(java.util.Locale.ROOT, "2026-11-26T03:07:%02d.000Z", second))
                .put("event", code).put("message", "private detail").toString();
    }

    @Test public void stallReportKeepsOnlyTheTwoBooleanFlags() throws Exception {
        File file = logs.newFile("piulink-android-20261126-00.jsonl");
        List<String> lines = new ArrayList<>();
        for (int flags = 1; flags <= 3; flags++) {
            lines.add(new JSONObject(line("stream.android.video_stalled", flags))
                    .put("fields", new JSONObject()
                            .put("receive_stalled", (flags & 1) != 0)
                            .put("render_stalled", (flags & 2) != 0)
                            .put("private_field", "private data")).toString());
        }
        lines.add(new JSONObject(line("stream.android.video_stalled", 4))
                .put("fields", new JSONObject().put("receive_stalled", "true")
                        .put("render_stalled", true)).toString());
        Files.write(file.toPath(), lines, StandardCharsets.UTF_8);
        JSONArray rows = new JSONArray();
        DiagnosticReport.recentEvents(new File[]{file}, rows);
        assertEquals(4, rows.length());
        for (int i = 0; i < 3; i++) assertEquals(i + 1, rows.getJSONObject(i).getInt("value"));
        assertFalse(rows.getJSONObject(3).has("value"));
        assertFalse(rows.toString().contains("private_field"));
        assertFalse(rows.toString().contains("private data"));
    }

    @Test public void connectionReasonsPreserveTypedCausesWithoutMessages() {
        assertEquals("timeout", DiagnosticReport.connectionReason(new java.io.IOException(
                new java.net.SocketTimeoutException("private details"))));
        assertEquals("dns", DiagnosticReport.connectionReason(new java.net.UnknownHostException("private name")));
        assertEquals("tls", DiagnosticReport.connectionReason(new javax.net.ssl.SSLHandshakeException("private details")));
        assertEquals("timeout", DiagnosticReport.connectionReason(
                new javax.net.ssl.SSLException("Read timed out", new java.net.SocketTimeoutException("timeout"))));
        assertEquals("unreachable", DiagnosticReport.connectionReason(
                new javax.net.ssl.SSLException("Reset", new java.net.SocketException("Connection reset"))));
        assertEquals("unreachable", DiagnosticReport.connectionReason(
                new javax.net.ssl.SSLException("Closed", new java.io.EOFException())));
        assertEquals("unknown", DiagnosticReport.connectionReason(new java.io.IOException("unreachable")));
        assertEquals("unreachable", DiagnosticReport.connectionReason(new java.net.SocketException("Connection reset")));
        assertEquals("rejected", DiagnosticReport.connectionReason(
                new com.limelight.nvstream.http.HostHttpResponseException(403, null)));
        assertEquals("timeout", DiagnosticReport.connectionReason(
                punchFailure("direct ICE checks timed out (local 2, remote 1)")));
        assertEquals("offline", DiagnosticReport.connectionReason(
                punchFailure("ICE signaling HTTP 404")));
        assertEquals("rejected", DiagnosticReport.connectionReason(
                punchFailure("peer description authentication failed")));
        assertEquals("unreachable", DiagnosticReport.connectionReason(
                punchFailure("no usable remote UDP candidates (local 2, remote 0)")));
        assertEquals("protocol", DiagnosticReport.connectionReason(
                punchFailure("invalid signaling response: EOF")));
    }

    private static com.limelight.computers.DirectInviteTunnel.PunchUnsuccessful punchFailure(String message) {
        try {
            java.lang.reflect.Constructor<com.limelight.computers.DirectInviteTunnel.PunchUnsuccessful> ctor =
                    com.limelight.computers.DirectInviteTunnel.PunchUnsuccessful.class
                            .getDeclaredConstructor(boolean.class, Exception.class);
            ctor.setAccessible(true);
            return ctor.newInstance(true, new java.io.IOException(message));
        } catch (Exception e) {
            throw new AssertionError(e);
        }
    }

    @Test public void infoPairRefreshFailureRemainsInfo() throws Exception {
        File file = logs.newFile("piulink-android-20261126-00.jsonl");
        String infoRefresh = new JSONObject(line("transfer.android.pair_refresh_failed", 1))
                .put("level", "INFO").toString();
        Files.write(file.toPath(), java.util.Collections.singletonList(infoRefresh), StandardCharsets.UTF_8);
        JSONArray rows = new JSONArray();
        DiagnosticReport.recentEvents(new File[]{file}, rows);
        assertEquals(1, rows.length());
        assertEquals("info", rows.getJSONObject(0).getString("level"));
    }

    @Test public void streamReasonMapsTimeoutAndUnreachableCodes() {
        assertEquals("timeout", DiagnosticReport.streamReason(-508));
        assertEquals("unreachable", DiagnosticReport.streamReason(-501));
        assertEquals("unreachable", DiagnosticReport.streamReason(-1));
        assertEquals("protocol", DiagnosticReport.streamReason(-104));
    }

    @Test public void playbackReportKeepsOnlyBoundedStateValues() throws Exception {
        File file = logs.newFile("piulink-android-20261126-00.jsonl");
        String[] events = {"video_format", "video_transfer", "decoder_recovery",
                "cursor_mode", "hdr_mode", "surface_state", "decoder_recovery", "cursor_mode", "video_transfer"};
        Object[] values = {0x100, 0, 2, 0, 1, 0, 12, "1", -1};
        List<String> lines = new ArrayList<>();
        for (int i = 0; i < events.length; i++) {
            lines.add(new JSONObject(line("stream.android." + events[i], i))
                    .put("fields", new JSONObject().put("state", values[i])
                            .put("private_field", "private data")).toString());
        }
        Files.write(file.toPath(), lines, StandardCharsets.UTF_8);
        JSONArray rows = new JSONArray();
        DiagnosticReport.recentEvents(new File[]{file}, rows);
        assertEquals(events.length, rows.length());
        for (int i = 0; i < 6; i++) assertEquals(values[i], rows.getJSONObject(i).get("value"));
        assertFalse(rows.getJSONObject(6).has("value"));
        assertFalse(rows.getJSONObject(7).has("value"));
        assertEquals("stream.android.video_transfer", rows.getJSONObject(8).getString("code"));
        assertFalse(rows.getJSONObject(8).has("value"));
        assertFalse(rows.toString().contains("private_field"));
        assertFalse(rows.toString().contains("private data"));
    }

    @Test public void hudBurstKeepsPriorityAndSamplesAtMostFourStats() throws Exception {
        File current = logs.newFile("piulink-android-20261126-00.jsonl");
        List<String> lines = new ArrayList<>();
        lines.add(line("stream.android.video_stalled", 0));
        lines.add(line("stream.hud.detailed_log_started", 1));
        for (int i = 0; i < 850; i++) lines.add(line("stream.hud.detailed_stats", 2 + i % 50));
        lines.add(line("stream.hud.detailed_log_stopped", 53));
        Files.write(current.toPath(), lines, StandardCharsets.UTF_8);
        assertTrue(current.length() > 65536);
        JSONArray rows = new JSONArray();
        DiagnosticReport.recentEvents(new File[]{current}, rows);
        assertEquals(7, rows.length());
        assertEquals("stream.android.video_stalled", rows.getJSONObject(0).getString("code"));
        assertEquals("stream.hud.detailed_log_started", rows.getJSONObject(1).getString("code"));
        assertEquals("stream.hud.detailed_log_stopped", rows.getJSONObject(6).getString("code"));
    }

    @Test public void pollingBurstAfterRestartPreservesLastStallAndStart() throws Exception {
        File previous = logs.newFile("piulink-android-20261126-00.jsonl");
        Files.write(previous.toPath(), java.util.Arrays.asList(line("stream.android.video_stalled", 0),
                line("diag.start", 1)), StandardCharsets.UTF_8);
        File current = logs.newFile("piulink-android-20261126-01.jsonl");
        List<String> burst = new ArrayList<>();
        for (int i = 2; i <= 42; i++) burst.add(line("legacy.message", i));
        burst.add(line("transfer.android.pair_refresh_failed", 43));
        burst.add(line("private.invalid", 44));
        burst.add("{");
        Files.write(current.toPath(), burst, StandardCharsets.UTF_8);

        JSONArray rows = new JSONArray();
        DiagnosticReport.recentEvents(new File[]{previous, current}, rows);
        // 1 video_stalled + 1 diag.start + at most 16 routine legacy.message + 1 pair_refresh_failed = 19
        assertEquals(19, rows.length());
        assertEquals("stream.android.video_stalled", rows.getJSONObject(0).getString("code"));
        assertEquals("diag.start", rows.getJSONObject(1).getString("code"));
        assertEquals("transfer.android.pair_refresh_failed", rows.getJSONObject(rows.length() - 1).getString("code"));
        long prior = 0;
        for (int i = 0; i < rows.length(); i++) {
            JSONObject event = rows.getJSONObject(i);
            assertTrue(event.getLong("time") > prior);
            prior = event.getLong("time");
        }
        assertFalse(rows.toString().contains("private.invalid"));
    }

    @Test public void unallowlistedTransferEventsAreFilteredOut() throws Exception {
        File file = logs.newFile("piulink-android-20261126-00.jsonl");
        Files.write(file.toPath(), java.util.Arrays.asList(
                line("diag.start", 1),
                line("transfer.android.tunnel_connected", 2),
                line("transfer.android.direct_fallback", 3),
                line("transfer.android.connected", 4)
        ), StandardCharsets.UTF_8);
        JSONArray rows = new JSONArray();
        DiagnosticReport.recentEvents(new File[]{file}, rows);
        assertEquals(2, rows.length());
        assertEquals("diag.start", rows.getJSONObject(0).getString("code"));
        assertEquals("transfer.android.connected", rows.getJSONObject(1).getString("code"));
    }

    @Test public void cancelledReasonAndPersistedBadReasonsAreSanitized() throws Exception {
        assertEquals("unknown", DiagnosticReport.connectionReason(
                punchFailure("direct ICE checks cancelled by user")));
        JSONArray stored = new JSONArray();
        stored.put(new JSONObject().put("time", 1765850000L).put("code", "connect.p2p").put("reason", "cancelled").put("value", 0));
        stored.put(new JSONObject().put("time", 1765850002L).put("code", "connect.p2p").put("reason", "bogus_reason").put("value", 0));
        stored.put(new JSONObject().put("time", 100L).put("code", "connect.p2p").put("reason", "timeout").put("value", 0));
        stored.put(new JSONObject().put("time", 1765850001L).put("code", "connect.bogus").put("reason", "timeout").put("value", 0));
        JSONArray out = new JSONArray();
        DiagnosticReport.appendSanitizedConnections(stored, out);
        assertEquals(2, out.length());
        assertEquals("cancelled", out.getJSONObject(0).getString("reason"));
        assertEquals("unknown", out.getJSONObject(1).getString("reason"));
    }

    @Test public void sanitizeDetailRedactsSensitiveTokensAndAddresses() {
        String raw = "connect failed 192.168.1.40:48989 via https://secret.example/x token=abc123 /data/user/0/app/a.txt";
        String clean = DiagnosticReport.sanitizeDetail(raw);
        assertNotNull(clean);
        assertFalse(clean.contains("192.168.1.40"));
        assertFalse(clean.contains("secret.example"));
        assertFalse(clean.contains("abc123"));
        assertFalse(clean.contains("/data/user/0"));
        assertTrue(clean.contains("[ip]"));
        assertTrue(clean.contains("[url]"));
        assertTrue(clean.contains("[redacted]"));
        assertTrue(clean.contains("[path]"));
    }

    @Test public void buildReportTrimsOversizedPayloadsAndNormalizesCrLf() throws Exception {
        JSONArray rows = new JSONArray();
        for (int i = 0; i < 120; i++) {
            rows.put(new JSONObject().put("time", 1765850000L + i).put("code", "crash.frame")
                    .put("symbol", "com.limelight.VeryLongClassNameForSizeTrimmingVerification.methodNumber" + i)
                    .put("value", i));
        }
        JSONObject report = DiagnosticReport.buildReport("0.3.394", "line1\r\nline2", rows);
        assertTrue(report.getJSONArray("events").length() <= 96);
        assertTrue(report.toString().getBytes(StandardCharsets.UTF_8).length <= 16384);
        assertTrue(report.getString("description").startsWith("line1\nline2"));
    }

    @Test public void toLegacyReportStripsDetailAndCaps16KiBPreservingPriority() throws Exception {
        JSONArray rows = new JSONArray();
        rows.put(new JSONObject().put("time", 1765850000L).put("code", "connect.p2p")
                .put("level", "error").put("reason", "timeout").put("detail", "should strip"));
        for (int i = 0; i < 160; i++) {
            rows.put(new JSONObject().put("time", 1765850001L + i).put("code", "legacy.message")
                    .put("symbol", "com.limelight.VeryLongClassNameForLegacySizeTrimmingTestCase.methodNumber" + i)
                    .put("value", i)
                    .put("detail", "x".repeat(120)));
        }
        JSONObject report = new JSONObject()
                .put("schema", 1)
                .put("platform", "android")
                .put("version", "0.3.394")
                .put("description", "connect [ip]")
                .put("events", rows);
        assertTrue(report.toString().getBytes(StandardCharsets.UTF_8).length > 16384);

        JSONObject legacy = DiagnosticReport.toLegacyReport(report);
        assertTrue(legacy.toString().getBytes(StandardCharsets.UTF_8).length <= 16384);
        assertEquals("connect [ip]", legacy.getString("description"));
        JSONArray legacyEvents = legacy.getJSONArray("events");
        assertTrue(legacyEvents.length() > 0);
        for (int i = 0; i < legacyEvents.length(); i++) {
            assertFalse(legacyEvents.getJSONObject(i).has("detail"));
        }
        assertEquals("connect.p2p", legacyEvents.getJSONObject(0).getString("code"));
    }

    @org.junit.Ignore("uploadReport uses Rust JNI moonlight-core.so on Android")
    @Test public void uploadReportRetriesOnceWithLegacyPayloadOnHttp400() throws Exception {
        assertLegacyFallbackOnStatus("HTTP/1.1 400 Bad Request");
    }

    @org.junit.Ignore("uploadReport uses Rust JNI moonlight-core.so on Android")
    @Test public void uploadReportRetriesOnceWithLegacyPayloadOnHttp413() throws Exception {
        assertLegacyFallbackOnStatus("HTTP/1.1 413 Payload Too Large");
    }

    private void assertLegacyFallbackOnStatus(String firstStatusLine) throws Exception {
        JSONArray rows = new JSONArray();
        for (int i = 0; i < 70; i++) {
            rows.put(new JSONObject().put("time", 1765850000L + i).put("code", "connect.p2p")
                    .put("level", "error").put("reason", "timeout")
                    .put("detail", "detail_" + i + "_" + "d".repeat(200)));
        }
        JSONObject report = new JSONObject()
                .put("schema", 1)
                .put("platform", "android")
                .put("version", "0.3.394")
                .put("description", "connect [ip]")
                .put("events", rows);
        int rawLen = report.toString().getBytes(StandardCharsets.UTF_8).length;
        assertTrue(rawLen > 16384 && rawLen <= 32768);

        List<byte[]> seenBodies = new ArrayList<>();
        try (java.net.ServerSocket server = new java.net.ServerSocket(0, 4, java.net.InetAddress.getByName("127.0.0.1"))) {
            Thread t = new Thread(() -> {
                try {
                    for (int attempt = 0; attempt < 2; attempt++) {
                        try (java.net.Socket s = server.accept()) {
                            java.io.InputStream in = s.getInputStream();
                            byte[] body = readHttpBody(in);
                            seenBodies.add(body);
                            String resp = attempt == 0
                                    ? firstStatusLine + "\r\nContent-Length: 0\r\n\r\n"
                                    : "HTTP/1.1 201 Created\r\nContent-Length: 20\r\n\r\n0123456789abcdef0123";
                            s.getOutputStream().write(resp.getBytes(StandardCharsets.US_ASCII));
                            s.getOutputStream().flush();
                        }
                    }
                } catch (Exception ignored) { }
            });
            t.start();
            String receipt = DiagnosticReport.uploadReport("http://127.0.0.1:" + server.getLocalPort(), report);
            t.join(5000);
            assertEquals("0123456789abcdef0123", receipt);
        }
        assertEquals(2, seenBodies.size());
        assertTrue(seenBodies.get(0).length > 16384);
        assertTrue(seenBodies.get(1).length <= 16384);
        JSONObject retryJson = new JSONObject(new String(seenBodies.get(1), StandardCharsets.UTF_8));
        JSONArray retryEvents = retryJson.getJSONArray("events");
        for (int i = 0; i < retryEvents.length(); i++) {
            assertFalse(retryEvents.getJSONObject(i).has("detail"));
        }
    }

    private static byte[] readHttpBody(java.io.InputStream in) throws Exception {
        java.io.ByteArrayOutputStream headerBuf = new java.io.ByteArrayOutputStream();
        int prev = -1, cur, match = 0;
        while ((cur = in.read()) != -1) {
            headerBuf.write(cur);
            if ((match == 0 || match == 2) && cur == '\r') match++;
            else if ((match == 1 || match == 3) && cur == '\n') match++;
            else match = (cur == '\r') ? 1 : 0;
            if (match == 4) break;
        }
        String headers = new String(headerBuf.toByteArray(), StandardCharsets.US_ASCII);
        int contentLength = 0;
        for (String line : headers.split("\r\n")) {
            int colon = line.indexOf(':');
            if (colon > 0 && line.substring(0, colon).trim().equalsIgnoreCase("Content-Length")) {
                contentLength = Integer.parseInt(line.substring(colon + 1).trim());
            }
        }
        byte[] body = new byte[contentLength];
        int off = 0;
        while (off < contentLength) {
            int r = in.read(body, off, contentLength - off);
            if (r < 0) break;
            off += r;
        }
        return body;
    }
}
