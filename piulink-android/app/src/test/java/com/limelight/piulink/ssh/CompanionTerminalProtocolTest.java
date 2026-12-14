package com.limelight.piulink.ssh;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.EOFException;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.Base64;
import org.json.JSONObject;
import org.junit.Test;
import static org.junit.Assert.*;

public class CompanionTerminalProtocolTest {

    @Test
    public void roundTripAllFrameTypes() throws Exception {
        ByteArrayOutputStream wire = new ByteArrayOutputStream();
        byte[] outputPayload = "Hello 远程终端\r\n".getBytes(StandardCharsets.UTF_8);
        byte[] inputPayload = "dir\r".getBytes(StandardCharsets.UTF_8);
        byte[] resizePayload = CompanionTerminalProtocol.encodeResizePayload(132, 43);
        byte[] exitPayload = new byte[] { 0x00, 0x00, 0x00, 0x2A };
        byte[] metaPayload = "{\"id\":\"s1\",\"shortId\":\"a1b2c3\",\"mode\":\"admin\",\"status\":\"live\"}"
                .getBytes(StandardCharsets.UTF_8);

        CompanionTerminalProtocol.writeFrame(wire, CompanionTerminalProtocol.FRAME_OUTPUT, outputPayload);
        CompanionTerminalProtocol.writeFrame(wire, CompanionTerminalProtocol.FRAME_INPUT, inputPayload);
        CompanionTerminalProtocol.writeFrame(wire, CompanionTerminalProtocol.FRAME_RESIZE, resizePayload);
        CompanionTerminalProtocol.writeFrame(wire, CompanionTerminalProtocol.FRAME_PING, CompanionTerminalProtocol.EMPTY_PAYLOAD);
        CompanionTerminalProtocol.writeFrame(wire, CompanionTerminalProtocol.FRAME_PONG, null);
        CompanionTerminalProtocol.writeFrame(wire, CompanionTerminalProtocol.FRAME_EXIT, exitPayload);
        CompanionTerminalProtocol.writeFrame(wire, CompanionTerminalProtocol.FRAME_META, metaPayload);

        ByteArrayInputStream in = new ByteArrayInputStream(wire.toByteArray());

        CompanionTerminalProtocol.Frame f1 = CompanionTerminalProtocol.readFrame(in);
        assertNotNull(f1);
        assertEquals(CompanionTerminalProtocol.FRAME_OUTPUT, f1.type);
        assertArrayEquals(outputPayload, f1.payload);

        CompanionTerminalProtocol.Frame f2 = CompanionTerminalProtocol.readFrame(in);
        assertNotNull(f2);
        assertEquals(CompanionTerminalProtocol.FRAME_INPUT, f2.type);
        assertArrayEquals(inputPayload, f2.payload);

        CompanionTerminalProtocol.Frame f3 = CompanionTerminalProtocol.readFrame(in);
        assertNotNull(f3);
        assertEquals(CompanionTerminalProtocol.FRAME_RESIZE, f3.type);
        assertArrayEquals(new byte[] { 0x00, (byte) 132, 0x00, 43 }, f3.payload);

        CompanionTerminalProtocol.Frame f4 = CompanionTerminalProtocol.readFrame(in);
        assertNotNull(f4);
        assertEquals(CompanionTerminalProtocol.FRAME_PING, f4.type);
        assertEquals(0, f4.payload.length);

        CompanionTerminalProtocol.Frame f5 = CompanionTerminalProtocol.readFrame(in);
        assertNotNull(f5);
        assertEquals(CompanionTerminalProtocol.FRAME_PONG, f5.type);
        assertEquals(0, f5.payload.length);

        CompanionTerminalProtocol.Frame f6 = CompanionTerminalProtocol.readFrame(in);
        assertNotNull(f6);
        assertEquals(CompanionTerminalProtocol.FRAME_EXIT, f6.type);
        assertEquals(42, CompanionTerminalProtocol.decodeExitCode(f6.payload));

        CompanionTerminalProtocol.Frame f7 = CompanionTerminalProtocol.readFrame(in);
        assertNotNull(f7);
        assertEquals(CompanionTerminalProtocol.FRAME_META, f7.type);
        CompanionTerminalProtocol.SessionInfo meta = CompanionTerminalProtocol.SessionInfo.parse(
                new String(f7.payload, StandardCharsets.UTF_8));
        assertEquals("a1b2c3", meta.shortId);
        assertTrue(meta.isAdmin());
        assertTrue(meta.isLive());

        // Clean EOF returns null
        assertNull(CompanionTerminalProtocol.readFrame(in));
    }

    @Test
    public void decodeNegativeExitCode() throws Exception {
        byte[] negOne = new byte[] { (byte) 0xFF, (byte) 0xFF, (byte) 0xFF, (byte) 0xFF };
        assertEquals(-1, CompanionTerminalProtocol.decodeExitCode(negOne));
    }

    @Test(expected = EOFException.class)
    public void truncatedFrameThrowsEof() throws Exception {
        byte[] truncated = new byte[] { CompanionTerminalProtocol.FRAME_OUTPUT, 0x00, 0x00, 0x00, 0x05, 'a', 'b' };
        CompanionTerminalProtocol.readFrame(new ByteArrayInputStream(truncated));
    }

    @Test(expected = IOException.class)
    public void oversizedFrameRejected() throws Exception {
        byte[] huge = new byte[] { CompanionTerminalProtocol.FRAME_OUTPUT, 0x10, 0x00, 0x00, 0x00 };
        CompanionTerminalProtocol.readFrame(new ByteArrayInputStream(huge));
    }

    @Test
    public void upgradeRequestAndResponseHandshake() throws Exception {
        byte[] reqBytes = CompanionTerminalProtocol.buildUpgradeRequest("sess-123", 100, 32, "192.168.1.8:48011");
        String req = new String(reqBytes, StandardCharsets.US_ASCII);
        assertTrue(req.startsWith("GET /v1/terminal/sessions/sess-123/attach?cols=100&rows=32 HTTP/1.1\r\n"));
        assertTrue(req.contains("Host: 192.168.1.8:48011\r\n"));
        assertTrue(req.contains("Connection: Upgrade\r\n"));
        assertTrue(req.contains("Upgrade: piulink-terminal-v1\r\n\r\n"));

        String okResp = "HTTP/1.1 101 Switching Protocols\r\n"
                + "Connection: Upgrade\r\n"
                + "Upgrade: piulink-terminal-v1\r\n\r\n";
        CompanionTerminalProtocol.readUpgradeResponse(
                new ByteArrayInputStream(okResp.getBytes(StandardCharsets.US_ASCII)));

        String notFoundResp = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n";
        try {
            CompanionTerminalProtocol.readUpgradeResponse(
                    new ByteArrayInputStream(notFoundResp.getBytes(StandardCharsets.US_ASCII)));
            fail("Expected UpgradeRejectedException");
        } catch (CompanionTerminalProtocol.UpgradeRejectedException rejected) {
            assertEquals(404, rejected.statusCode);
        }
    }

    @Test
    public void parseSessionListAndTranscriptModels() throws Exception {
        String listJson = "{"
                + "\"protocolVersion\":\"1\","
                + "\"platform\":\"windows\","
                + "\"defaultShell\":\"pwsh.exe\","
                + "\"supportsAdmin\":true,"
                + "\"sessions\":["
                + "  {\"id\":\"id-live\",\"shortId\":\"aa11bb\",\"title\":\"PowerShell\",\"shell\":\"pwsh.exe\","
                + "   \"mode\":\"admin\",\"status\":\"live\",\"pid\":4321,\"cols\":120,\"rows\":30,"
                + "   \"createdAtUtc\":\"2026-12-14T08:00:00Z\",\"lastActiveAtUtc\":\"2026-12-14T08:10:00Z\","
                + "   \"exitCode\":null,\"attachedClients\":2,\"localWindowOpen\":true,\"preview\":\"PS C:\\\\> \"},"
                + "  {\"id\":\"id-hist\",\"shortId\":\"cc22dd\",\"title\":\"\",\"shell\":\"cmd.exe\","
                + "   \"mode\":\"standard\",\"status\":\"exited\",\"pid\":0,\"cols\":80,\"rows\":24,"
                + "   \"createdAtUtc\":\"2026-12-14T07:00:00Z\",\"lastActiveAtUtc\":\"2026-12-14T07:05:00Z\","
                + "   \"exitCode\":0,\"attachedClients\":0,\"localWindowOpen\":false,\"preview\":\"done\"}"
                + "]}";

        CompanionTerminalProtocol.SessionListResponse list =
                CompanionTerminalProtocol.SessionListResponse.parse(listJson);
        assertEquals("1", list.protocolVersion);
        assertEquals("windows", list.platform);
        assertEquals("pwsh.exe", list.defaultShell);
        assertTrue(list.supportsAdmin);
        assertEquals(1, list.liveSessions().size());
        assertEquals(1, list.historySessions().size());

        CompanionTerminalProtocol.SessionInfo live = list.liveSessions().get(0);
        assertEquals("id-live", live.id);
        assertEquals("aa11bb", live.shortId);
        assertTrue(live.isAdmin());
        assertEquals("管理员", live.modeBadge());
        assertNull(live.exitCode);
        assertEquals(2, live.attachedClients);
        assertTrue(live.localWindowOpen);

        CompanionTerminalProtocol.SessionInfo hist = list.historySessions().get(0);
        assertFalse(hist.isLive());
        assertFalse(hist.isAdmin());
        assertEquals("标准", hist.modeBadge());
        assertEquals("cmd.exe", hist.displayTitle());
        assertEquals(Integer.valueOf(0), hist.exitCode);

        String sample = "\u001B[32mOK\u001B[0m 测试输出";
        String b64 = Base64.getEncoder().encodeToString(sample.getBytes(StandardCharsets.UTF_8));
        String transcriptJson = "{\"id\":\"id-hist\",\"shortId\":\"cc22dd\",\"status\":\"exited\","
                + "\"mode\":\"standard\",\"exitCode\":0,\"transcriptBase64\":\"" + b64 + "\"}";
        CompanionTerminalProtocol.TranscriptResponse tr =
                CompanionTerminalProtocol.TranscriptResponse.parse(transcriptJson);
        assertEquals(sample, tr.decodeUtf8());
        assertEquals("OK 测试输出", CompanionTerminalProtocol.stripAnsi(tr.decodeUtf8()));
    }

    @Test
    public void buildCreateSessionBodyAndFormatAdminDeniedError() throws Exception {
        byte[] body = CompanionTerminalProtocol.buildCreateSessionBody("admin", null, null, 100, 30, true);
        JSONObject parsed = new JSONObject(new String(body, StandardCharsets.UTF_8));
        assertEquals("admin", parsed.getString("mode"));
        assertTrue(parsed.isNull("shell"));
        assertTrue(parsed.isNull("title"));
        assertEquals(100, parsed.getInt("cols"));
        assertEquals(30, parsed.getInt("rows"));
        assertTrue(parsed.getBoolean("openLocalWindow"));

        String msg = CompanionTerminalProtocol.formatUserError(403, "{\"error\":\"admin_elevation_denied\"}");
        assertTrue(msg.contains("管理员"));
        assertTrue(msg.contains("UAC"));
    }
}
