package com.limelight.piulink.ssh;

import android.content.SharedPreferences;
import android.util.Base64;

import com.limelight.piulink.PiuLinkRustBridge;

import org.json.JSONObject;

import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.io.PipedInputStream;
import java.io.PipedOutputStream;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.atomic.AtomicBoolean;

/** Pure-Rust OpenSSH transport backed by {@code russh} via {@link PiuLinkRustBridge}. */
public final class SshConnection implements TerminalTransport {
    public interface TrustPrompt { boolean accept(String endpoint, String fingerprint); }

    private volatile String sessionId;
    private volatile boolean ended;
    private final String initialCommand;

    public SshConnection() { initialCommand = null; }

    SshConnection(boolean windows) {
        initialCommand = PersistentShell.command(windows);
    }

    @Override public boolean sessionEnded() { return ended; }
    private volatile String host;
    private volatile int port;
    private volatile String user;
    private volatile String privatePem;
    private volatile SharedPreferences trustedPrefs;
    private volatile TrustPrompt trustPrompt;
    private volatile OutputStream input;
    private volatile Thread pollThread;
    private final AtomicBoolean cancelled = new AtomicBoolean();
    private volatile int columns = 80, rows = 24;

    public void connect(SshProfile profile, byte[] privateKey,
                        SharedPreferences trusted, TrustPrompt prompt) throws Exception {
        if (privateKey == null) throw new IOException("Device SSH key required");
        if (cancelled.get()) throw new IOException("Connection cancelled");
        this.host = profile.host;
        this.port = profile.port;
        this.user = profile.user;
        this.privatePem = new String(privateKey, StandardCharsets.UTF_8);
        this.trustedPrefs = trusted;
        this.trustPrompt = prompt;
        openRustSession();
    }

    private String trustedKey() {
        return host + ":" + port;
    }

    private void openRustSession() throws Exception {
        try {
            String keyId = trustedKey();
            String expectedKey = trustedPrefs != null ? trustedPrefs.getString(keyId, null) : null;
            JSONObject rpc = new JSONObject();
            rpc.put("host", host);
            rpc.put("port", port);
            rpc.put("user", user);
            if (initialCommand != null) rpc.put("initialCommand", initialCommand);
            rpc.put("privatePem", privatePem);
            if (expectedKey != null) {
                rpc.put("expectedHostKeyB64", expectedKey);
            }
            rpc.put("cols", columns);
            rpc.put("rows", rows);
            String raw = PiuLinkRustBridge.invoke("sshBeginConnect", rpc.toString());
            JSONObject resp = new JSONObject(raw);
            if (!resp.optBoolean("ok", false)) {
                throw new IOException(resp.optString("error", "Rust SSH connect failed"));
            }
            JSONObject data = resp.getJSONObject("data");
            String status = data.optString("status", "");
            String sid;
            if ("needsTrust".equals(status)) {
                String pendingId = data.getString("pendingId");
                String observedKey = data.optString("hostKeyB64", "");
                String fp = data.optString("fingerprint", "");
                boolean accepted = false;
                try {
                    if (!cancelled.get() && trustPrompt != null && !observedKey.isEmpty()) {
                        accepted = trustPrompt.accept(keyId, fp) && !cancelled.get();
                    }
                } finally {
                    JSONObject trustRpc = new JSONObject();
                    trustRpc.put("pendingId", pendingId);
                    trustRpc.put("accepted", accepted);
                    String trustRaw = PiuLinkRustBridge.invoke("sshCompleteTrust", trustRpc.toString());
                    JSONObject trustResp = new JSONObject(trustRaw);
                    if (!accepted) {
                        throw new IOException("Host key rejected");
                    }
                    if (!trustResp.optBoolean("ok", false)) {
                        throw new IOException(trustResp.optString("error", "Rust SSH trust completion failed"));
                    }
                    JSONObject trustData = trustResp.getJSONObject("data");
                    sid = trustData.getString("sessionId");
                    if (trustedPrefs != null && !observedKey.isEmpty()) {
                        trustedPrefs.edit().putString(keyId, observedKey).apply();
                    }
                }
            } else {
                sid = data.getString("sessionId");
            }
            synchronized (this) {
                if (!cancelled.get()) {
                    this.sessionId = sid;
                    return;
                }
            }
            closeRustSession(sid);
            throw new IOException("Connection cancelled");
        } finally {
            this.privatePem = null;
        }
    }

    public InputStream openShell(boolean windows) throws Exception {
        if (cancelled.get()) throw new IOException("Connection cancelled");
        if (sessionId == null) {
            openRustSession();
        }
        final String sid = sessionId;
        final PipedInputStream pipeIn = new PipedInputStream(65536);
        final PipedOutputStream pipeOut = new PipedOutputStream(pipeIn);

        this.input = new OutputStream() {
            @Override public void write(int b) throws IOException {
                write(new byte[] { (byte) b }, 0, 1);
            }
            @Override public void write(byte[] b, int off, int len) throws IOException {
                if (cancelled.get() || sid == null || len <= 0) return;
                byte[] slice = (off == 0 && len == b.length) ? b : java.util.Arrays.copyOfRange(b, off, off + len);
                try {
                    JSONObject p = new JSONObject();
                    p.put("sessionId", sid);
                    p.put("dataB64", Base64.encodeToString(slice, Base64.NO_WRAP));
                    JSONObject sendResp = new JSONObject(PiuLinkRustBridge.invoke("sshSend", p.toString()));
                    if (!sendResp.optBoolean("ok", false)) {
                        throw new IOException(sendResp.optString("error", "Rust sshSend failed"));
                    }
                } catch (IOException ioEx) {
                    throw ioEx;
                } catch (Exception e) {
                    throw new IOException(e);
                }
            }
        };

        Thread poller = new Thread(() -> {
            try {
                while (!cancelled.get() && sid.equals(sessionId)) {
                    JSONObject p = new JSONObject().put("sessionId", sid);
                    JSONObject resp = new JSONObject(PiuLinkRustBridge.invoke("sshPoll", p.toString()));
                    if (!resp.optBoolean("ok", false)) break;
                    JSONObject data = resp.optJSONObject("data");
                    if (data == null) break;
                    String b64 = data.optString("dataB64", "");
                    if (!b64.isEmpty()) {
                        byte[] chunk = Base64.decode(b64, Base64.DEFAULT);
                        if (chunk.length > 0) {
                            pipeOut.write(chunk);
                            pipeOut.flush();
                        }
                    }
                    if (data.optBoolean("closed", false)) {
                        ended = true;
                        break;
                    }
                    if (b64.isEmpty()) {
                        Thread.sleep(25);
                    }
                }
            } catch (Exception ignored) {
            } finally {
                try { pipeOut.close(); } catch (Exception ignored) {}
            }
        }, "PiuLink-RustSshPoll");
        poller.setDaemon(true);
        poller.start();
        this.pollThread = poller;
        return pipeIn;
    }

    public OutputStream captureInput() { return input; }

    public void send(OutputStream out, String data) throws IOException {
        sendBytes(out, data.getBytes(StandardCharsets.UTF_8));
    }

    @Override
    public void sendBytes(OutputStream out, byte[] data) throws IOException {
        if (out != null && !cancelled.get()) {
            out.write(data);
            out.flush();
        }
    }

    public void resize(int cols, int lines) {
        columns = Math.max(2, Math.min(500, cols));
        rows = Math.max(2, Math.min(300, lines));
        String sid = sessionId;
        if (sid != null) {
            try {
                JSONObject p = new JSONObject();
                p.put("sessionId", sid);
                p.put("cols", columns);
                p.put("rows", rows);
                PiuLinkRustBridge.invoke("sshResize", p.toString());
            } catch (Exception ignored) {
            }
        }
    }

    private static void closeRustSession(String sid) {
        if (sid == null) return;
        try {
            PiuLinkRustBridge.invoke("sshClose", new JSONObject().put("sessionId", sid).toString());
        } catch (Exception ignored) {
        }
    }

    public void detach() {
        input = null;
        privatePem = null;
        String old;
        synchronized (this) {
            old = sessionId;
            sessionId = null;
        }
        closeRustSession(old);
        Thread t = pollThread;
        pollThread = null;
        if (t != null) t.interrupt();
    }

    public void cancel() { cancelled.set(true); }

    @Override public void close() {
        cancel();
        detach();
    }
}
