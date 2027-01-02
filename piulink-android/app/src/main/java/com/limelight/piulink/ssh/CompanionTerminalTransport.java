package com.limelight.piulink.ssh;

import android.content.Context;
import android.content.SharedPreferences;
import android.util.Base64;

import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.piulink.PiuLinkRustBridge;
import com.limelight.piulink.access.DeviceAccessFlow;
import com.limelight.utils.NetHelper;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.io.PipedInputStream;
import java.io.PipedOutputStream;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Thin Android wrapper over pure-Rust `piulink-terminal-v1` mTLS transport
 * (`android_app/companion_term.rs`). Zero Java SSLSocket/PairedSocketTls usage.
 */
public final class CompanionTerminalTransport implements TerminalTransport {
    private static final int PIPE_BUFFER_BYTES = 64 * 1024;
    private static final OutputStream RUST_OUT_MARKER = new ByteArrayOutputStream(0);

    public interface MetaListener {
        void onMeta(CompanionTerminalProtocol.SessionInfo info);
        void onExit(int exitCode);
    }

    private final Context context;
    private final String host;
    private final String uniqueId;
    private final String sessionId;
    private final MetaListener metaListener;

    private final AtomicBoolean cancelled = new AtomicBoolean();
    private volatile String rustConnId;
    private volatile PipedOutputStream outputPipe;
    private volatile int columns = 80;
    private volatile int rows = 24;
    private volatile boolean ended;
    private volatile Integer exitCode;

    public CompanionTerminalTransport(Context context, String host, String uniqueId,
                                      String sessionId, MetaListener metaListener) {
        this.context = context.getApplicationContext();
        this.host = host;
        this.uniqueId = uniqueId;
        this.sessionId = sessionId;
        this.metaListener = metaListener;
    }

    @Override
    public void connect(SshProfile profile, byte[] key, SharedPreferences trusted,
                        SshConnection.TrustPrompt prompt) throws Exception {
        connect();
    }

    public void connect() throws Exception {
        if (cancelled.get()) throw new IOException("Connection cancelled");
        String cleanHost = NetHelper.stripIpv6Zone(host);
        ComputerDetails paired = CompanionTerminalClient.resolvePairedComputer(context, cleanHost, uniqueId, null);
        if (paired == null || paired.serverCert == null) {
            throw new IOException("请先与电脑完成配对后再连接远程终端");
        }
        String hostId = paired.uuid != null ? paired.uuid : uniqueId;
        int companionPort = DeviceAccessFlow.companionPort(context, hostId, cleanHost);

        JSONObject params = new JSONObject();
        params.put("host", cleanHost);
        params.put("port", companionPort);
        params.put("sessionId", sessionId);
        params.put("cols", columns);
        params.put("rows", rows);
        params.put("serverCertDerB64", Base64.encodeToString(paired.serverCert.getEncoded(), Base64.NO_WRAP));

        try {
            JSONObject resp = PiuLinkRustBridge.invoke("companionTermConnect", params);
            String id = resp.getString("connId");
            synchronized (this) {
                if (!cancelled.get()) {
                    rustConnId = id;
                    return;
                }
            }
            closeRustConnection(id);
            throw new IOException("Connection cancelled");
        } catch (IOException err) {
            String msg = err.getMessage();
            if (msg != null && msg.startsWith("HTTP_")) {
                int colon = msg.indexOf(':');
                if (colon > 5) {
                    try {
                        int code = Integer.parseInt(msg.substring(5, colon));
                        throw new CompanionTerminalProtocol.UpgradeRejectedException(code, msg.substring(colon + 1).trim());
                    } catch (NumberFormatException ignored) { }
                }
            }
            throw err;
        }
    }

    @Override
    public InputStream openShell(boolean windows) throws Exception {
        final String id = rustConnId;
        if (cancelled.get() || id == null) {
            throw new IOException("Terminal transport is not connected");
        }
        PipedInputStream pipeIn = new PipedInputStream(PIPE_BUFFER_BYTES);
        PipedOutputStream pipeOut = new PipedOutputStream(pipeIn);
        outputPipe = pipeOut;

        Thread reader = new Thread(() -> pollLoop(id, pipeOut), "companion-term-rust-poll");
        reader.setDaemon(true);
        reader.start();
        return pipeIn;
    }

    private void pollLoop(String id, PipedOutputStream pipeOut) {
        try {
            while (!cancelled.get()) {
                JSONObject p = new JSONObject();
                p.put("connId", id);
                JSONObject res = PiuLinkRustBridge.invoke("companionTermPoll", p);
                String outB64 = res.optString("outputB64", "");
                if (!outB64.isEmpty()) {
                    byte[] bytes = Base64.decode(outB64, Base64.DEFAULT);
                    if (bytes.length > 0) {
                        pipeOut.write(bytes);
                        pipeOut.flush();
                    }
                }
                JSONArray metas = res.optJSONArray("metaJsons");
                if (metas != null && metaListener != null) {
                    for (int i = 0; i < metas.length(); i++) {
                        try {
                            metaListener.onMeta(CompanionTerminalProtocol.SessionInfo.parse(metas.getString(i)));
                        } catch (Exception ignored) { }
                    }
                }
                if (!res.isNull("exitCode")) {
                    int code = res.optInt("exitCode", 0);
                    exitCode = code;
                    ended = true;
                    if (metaListener != null) metaListener.onExit(code);
                    break;
                }
                if (res.optBoolean("closed", false)) {
                    break;
                }
                Thread.sleep(outB64.isEmpty() ? 35 : 5);
            }
        } catch (Exception ignored) {
            // Normal on detach/cancel
        } finally {
            closeQuietly(pipeOut);
        }
    }

    @Override
    public OutputStream captureInput() {
        return rustConnId != null ? RUST_OUT_MARKER : null;
    }

    @Override
    public void send(OutputStream out, String data) throws IOException {
        if (data == null || data.isEmpty()) return;
        sendBytes(out, data.getBytes(StandardCharsets.UTF_8));
    }

    @Override
    public void sendBytes(OutputStream out, byte[] data) throws IOException {
        String id = rustConnId;
        if (id == null || cancelled.get() || data == null || data.length == 0) return;
        try {
            JSONObject p = new JSONObject();
            p.put("connId", id);
            p.put("dataB64", Base64.encodeToString(data, Base64.NO_WRAP));
            PiuLinkRustBridge.invoke("companionTermSend", p);
        } catch (Exception e) {
            throw new IOException(e.getMessage(), e);
        }
    }

    @Override
    public void resize(int columns, int rows) {
        this.columns = Math.max(2, Math.min(500, columns));
        this.rows = Math.max(2, Math.min(300, rows));
        String id = rustConnId;
        if (id == null || cancelled.get()) return;
        try {
            JSONObject p = new JSONObject();
            p.put("connId", id);
            p.put("cols", this.columns);
            p.put("rows", this.rows);
            PiuLinkRustBridge.invoke("companionTermResize", p);
        } catch (Exception ignored) { }
    }

    @Override
    public boolean sessionEnded() {
        return ended;
    }

    public Integer getExitCode() {
        return exitCode;
    }

    @Override
    public void cancel() {
        cancelled.set(true);
        String id;
        synchronized (this) {
            id = rustConnId;
            rustConnId = null;
        }
        closeQuietly(outputPipe);
        closeRustConnection(id);
    }

    private static void closeRustConnection(String id) {
        if (id != null) {
            try {
                JSONObject p = new JSONObject();
                p.put("connId", id);
                PiuLinkRustBridge.invoke("companionTermClose", p);
            } catch (Exception ignored) { }
        }
    }

    @Override
    public void close() {
        cancel();
    }

    private static void closeQuietly(AutoCloseable resource) {
        if (resource == null) return;
        try {
            resource.close();
        } catch (Exception ignored) { }
    }
}
