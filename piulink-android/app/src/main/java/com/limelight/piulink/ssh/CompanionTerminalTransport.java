package com.limelight.piulink.ssh;

import android.content.Context;
import android.content.SharedPreferences;
import android.net.Network;
import com.limelight.binding.PlatformBinding;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.LimelightCryptoProvider;
import com.limelight.piulink.PairedSocketTls;
import com.limelight.piulink.access.DeviceAccessFlow;
import com.limelight.utils.NetHelper;
import java.io.IOException;
import java.io.InputStream;
import java.io.InterruptedIOException;
import java.io.OutputStream;
import java.io.PipedInputStream;
import java.io.PipedOutputStream;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.util.Collections;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import javax.net.ssl.SSLSocket;

/**
 * Full-duplex {@code piulink-terminal-v1} transport over paired mTLS {@link SSLSocket}.
 * Disconnecting closes only the client socket and leaves the remote host terminal session alive.
 */
public final class CompanionTerminalTransport implements TerminalTransport {
    private static final int CONNECT_TIMEOUT_MS = 7000;
    private static final int HANDSHAKE_TIMEOUT_MS = 10000;
    private static final int KEEPALIVE_SECONDS = 15;
    private static final int PIPE_BUFFER_BYTES = 64 * 1024;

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
    private final Object writeLock = new Object();

    private volatile Socket rawSocket;
    private volatile SSLSocket tlsSocket;
    private volatile OutputStream wireOut;
    private volatile PipedOutputStream outputPipe;
    private volatile ScheduledExecutorService keepalive;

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
        Socket socket = openTcpSocket(cleanHost, companionPort);
        LimelightCryptoProvider keys = PlatformBinding.getCryptoProvider(context);
        SSLSocket tls = PairedSocketTls.handshake(socket,
                Collections.singletonList(paired.serverCert), true,
                keys.getClientCertificate(), keys.getClientPrivateKey());
        tlsSocket = tls;
        if (cancelled.get()) {
            closeQuietly(tls);
            throw new IOException("Connection cancelled");
        }
        String authority = NetHelper.formatAuthorityHost(cleanHost) + ":" + companionPort;
        OutputStream out = tls.getOutputStream();
        InputStream in = tls.getInputStream();
        out.write(CompanionTerminalProtocol.buildUpgradeRequest(sessionId, columns, rows, authority));
        out.flush();
        CompanionTerminalProtocol.readUpgradeResponse(in);
        tls.setSoTimeout(0);
        wireOut = out;
    }

    private Socket openTcpSocket(String cleanHost, int companionPort) throws IOException {
        Network lan = NetHelper.getBindableLocalNetworkForAddress(context, cleanHost);
        try {
            return connectSocket(cleanHost, companionPort, lan);
        } catch (IOException | SecurityException denied) {
            if (lan == null || cancelled.get()
                    || (!(denied instanceof SecurityException) && !NetHelper.isNetworkBindingDenied(denied))) {
                throw denied;
            }
            NetHelper.noteDirectNetworkBindingDenied(lan);
            return connectSocket(cleanHost, companionPort, null);
        }
    }

    private Socket connectSocket(String cleanHost, int companionPort, Network network) throws IOException {
        if (cancelled.get()) throw new InterruptedIOException("Connection cancelled");
        Socket socket = new Socket();
        rawSocket = socket;
        try {
            if (network != null) network.bindSocket(socket);
            socket.setTcpNoDelay(true);
            socket.connect(new InetSocketAddress(cleanHost, companionPort), CONNECT_TIMEOUT_MS);
            socket.setSoTimeout(HANDSHAKE_TIMEOUT_MS);
            return socket;
        } catch (IOException | SecurityException e) {
            closeQuietly(socket);
            throw e;
        }
    }

    @Override
    public InputStream openShell(boolean windows) throws Exception {
        SSLSocket tls = tlsSocket;
        if (cancelled.get() || tls == null || tls.isClosed()) {
            throw new IOException("Terminal transport is not connected");
        }
        PipedInputStream pipeIn = new PipedInputStream(PIPE_BUFFER_BYTES);
        PipedOutputStream pipeOut = new PipedOutputStream(pipeIn);
        outputPipe = pipeOut;

        startKeepalive();

        final InputStream wireIn = tls.getInputStream();
        Thread reader = new Thread(() -> readLoop(wireIn, pipeOut), "companion-term-read");
        reader.setDaemon(true);
        reader.start();
        return pipeIn;
    }

    private void startKeepalive() {
        ScheduledExecutorService scheduler = Executors.newSingleThreadScheduledExecutor(r -> {
            Thread t = new Thread(r, "companion-term-ping");
            t.setDaemon(true);
            return t;
        });
        keepalive = scheduler;
        scheduler.scheduleWithFixedDelay(() -> {
            if (cancelled.get()) return;
            try {
                sendFrame(CompanionTerminalProtocol.FRAME_PING, CompanionTerminalProtocol.EMPTY_PAYLOAD);
            } catch (IOException ignored) {
                // Reader thread will notice socket closure and clean up.
            }
        }, KEEPALIVE_SECONDS, KEEPALIVE_SECONDS, TimeUnit.SECONDS);
    }

    private void readLoop(InputStream wireIn, PipedOutputStream pipeOut) {
        try {
            while (!cancelled.get()) {
                CompanionTerminalProtocol.Frame frame = CompanionTerminalProtocol.readFrame(wireIn);
                if (frame == null) break;
                switch (frame.type) {
                    case CompanionTerminalProtocol.FRAME_OUTPUT:
                        if (frame.payload.length > 0) {
                            pipeOut.write(frame.payload);
                            pipeOut.flush();
                        }
                        break;
                    case CompanionTerminalProtocol.FRAME_PING:
                        try {
                            sendFrame(CompanionTerminalProtocol.FRAME_PONG, CompanionTerminalProtocol.EMPTY_PAYLOAD);
                        } catch (IOException ignored) { }
                        break;
                    case CompanionTerminalProtocol.FRAME_PONG:
                        break;
                    case CompanionTerminalProtocol.FRAME_EXIT:
                        int code = CompanionTerminalProtocol.decodeExitCode(frame.payload);
                        exitCode = code;
                        ended = true;
                        if (metaListener != null) metaListener.onExit(code);
                        return;
                    case CompanionTerminalProtocol.FRAME_META:
                        try {
                            String json = new String(frame.payload, StandardCharsets.UTF_8);
                            CompanionTerminalProtocol.SessionInfo info = CompanionTerminalProtocol.SessionInfo.parse(json);
                            if (metaListener != null) metaListener.onMeta(info);
                        } catch (Exception ignored) { }
                        break;
                    default:
                        break;
                }
            }
        } catch (IOException ignored) {
            // Normal on detach/cancel or peer disconnect.
        } finally {
            closeQuietly(pipeOut);
            stopKeepalive();
        }
    }

    @Override
    public OutputStream captureInput() {
        return wireOut;
    }

    @Override
    public void send(OutputStream out, String data) throws IOException {
        if (out == null || data == null || data.isEmpty()) return;
        sendFrame(CompanionTerminalProtocol.FRAME_INPUT, data.getBytes(StandardCharsets.UTF_8));
    }

    @Override
    public void sendBytes(OutputStream out, byte[] data) throws IOException {
        if (out == null || data == null || data.length == 0) return;
        sendFrame(CompanionTerminalProtocol.FRAME_INPUT, data);
    }

    @Override
    public void resize(int columns, int rows) {
        this.columns = Math.max(2, Math.min(500, columns));
        this.rows = Math.max(2, Math.min(300, rows));
        if (wireOut == null || cancelled.get()) return;
        try {
            sendFrame(CompanionTerminalProtocol.FRAME_RESIZE,
                    CompanionTerminalProtocol.encodeResizePayload(this.columns, this.rows));
        } catch (IOException ignored) { }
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
        stopKeepalive();
        closeQuietly(tlsSocket);
        closeQuietly(rawSocket);
        closeQuietly(outputPipe);
    }

    @Override
    public void close() {
        cancel();
    }

    private void sendFrame(byte type, byte[] payload) throws IOException {
        OutputStream out = wireOut;
        if (out == null || cancelled.get()) throw new IOException("Terminal disconnected");
        synchronized (writeLock) {
            if (wireOut == null || cancelled.get()) throw new IOException("Terminal disconnected");
            CompanionTerminalProtocol.writeFrame(out, type, payload);
        }
    }

    private void stopKeepalive() {
        ScheduledExecutorService scheduler = keepalive;
        keepalive = null;
        if (scheduler != null) scheduler.shutdownNow();
    }

    private static void closeQuietly(AutoCloseable resource) {
        if (resource == null) return;
        try {
            resource.close();
        } catch (Exception ignored) { }
    }
}
