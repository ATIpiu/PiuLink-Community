package com.limelight.piulink.transfer;

import android.content.Context;
import android.net.Network;
import android.os.Build;
import android.provider.Settings;
import org.json.JSONObject;
import com.limelight.LimeLog;
import com.limelight.computers.ComputerDatabaseManager;
import com.limelight.computers.ConnectionHistory;
import com.limelight.computers.DirectInviteTunnel;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.binding.PlatformBinding;
import com.limelight.utils.NetHelper;
import javax.net.ssl.HttpsURLConnection;
import java.io.*;
import java.net.*;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.concurrent.*;
import java.util.concurrent.atomic.AtomicLong;

public final class FileTransferClient implements AutoCloseable {
    private static final ExecutorService pairingRefreshWorker = Executors.newSingleThreadExecutor();
    private static final java.util.concurrent.atomic.AtomicBoolean pairingRefreshRunning = new java.util.concurrent.atomic.AtomicBoolean();
    private static final Object[] PAIRING_STRIPES = new Object[32];
    static {
        for (int i = 0; i < PAIRING_STRIPES.length; i++) PAIRING_STRIPES[i] = new Object();
    }
    private static volatile String cachedDeviceId;
    private static final int DEFAULT_TRANSFER_SO_TIMEOUT_MS = 30_000;

    private static Object pairingLockFor(String host) {
        int idx = host == null ? 0 : (host.hashCode() & 0x7fffffff) % PAIRING_STRIPES.length;
        return PAIRING_STRIPES[idx];
    }
    private static final ScheduledExecutorService watchdog = Executors.newSingleThreadScheduledExecutor(r -> {
        Thread thread = new Thread(r, "PiuLink transfer timeout"); thread.setDaemon(true); return thread;
    });
    private static final long PAIR_REFRESH_LOG_THROTTLE_MS = 300_000L;
    private static final ConcurrentHashMap<String, Long> lastPairRefreshFailureLogMs = new ConcurrentHashMap<>();
    private static volatile long lastPairingRefreshMs;
    private final Context context;
    private final String host;
    private final String deviceId;
    private volatile boolean cancelled;
    private final Object socketLock = new Object();
    private final java.util.Set<Socket> inFlightSockets =
            java.util.Collections.newSetFromMap(new java.util.IdentityHashMap<>());
    private volatile Socket activeSocket;
    private volatile HttpURLConnection activePairing;
    private String token;
    private ComputerDetails pairedComputer;
    private int port = 48012;

    public FileTransferClient(Context context, String host) {
        this.context = context.getApplicationContext(); this.host = host;
        this.deviceId = deviceId(context);
    }

    public static void bootstrap(Context context, String host) throws Exception {
        try (FileTransferClient client = new FileTransferClient(context, host)) { client.pair(); }
    }

    public static void bootstrap(Context context, String host, ComputerDetails computer) throws Exception {
        try (FileTransferClient client = new FileTransferClient(context, host)) { client.pair(computer); }
    }

    public static void refreshKnownPairings(Context context) {
        refreshKnownPairings(context, false);
    }

    public static void refreshKnownPairings(Context context, boolean networkChanged) {
        if (com.limelight.Game.activeInstance != null) return;
        Context application = context.getApplicationContext();
        long now = android.os.SystemClock.elapsedRealtime();
        if ((!networkChanged && lastPairingRefreshMs != 0 && now - lastPairingRefreshMs < 15000) ||
                !pairingRefreshRunning.compareAndSet(false, true)) return;
        lastPairingRefreshMs = now;
        pairingRefreshWorker.execute(() -> {
            try {
                ComputerDatabaseManager database = new ComputerDatabaseManager(application);
                try {
                    java.util.List<ComputerDetails> computers = database.getAllComputers();
                    for (ComputerDetails computer : computers) {
                        if (computer.serverCert == null) continue;
                        try (TransferHostResolver resolver = new TransferHostResolver()) {
                            String host = resolver.resolve(application, computer);
                            try (FileTransferClient client = new FileTransferClient(application, host)) {
                                // The paired streaming certificate can restore a missing or
                                // rotated transfer token without another approval gesture.
                                client.pair(false, tokenForComputer(application, computer), computer);
                            }
                        } catch (Exception error) {
                            String hostKey = computer.uuid != null ? computer.uuid : "unknown";
                            if (shouldLogPairRefreshFailure(hostKey, android.os.SystemClock.elapsedRealtime())) {
                                LimeLog.infoEvent("transfer.android.pair_refresh_failed", "file-transfer",
                                        "file receiver address refresh skipped: " + error.getClass().getSimpleName(),
                                        null, LimeLog.fields("host_identity_known", true));
                            }
                        }
                    }
                } finally { database.close(); }
            } catch (Exception error) {
                if (shouldLogPairRefreshFailure("__db__", android.os.SystemClock.elapsedRealtime())) {
                    LimeLog.infoEvent("transfer.android.pair_refresh_failed", "file-transfer",
                            "file receiver address refresh skipped: " + error.getClass().getSimpleName(),
                            null, null);
                }
            } finally { pairingRefreshRunning.set(false); }
        });
    }

    private static boolean shouldLogPairRefreshFailure(String key, long nowMs) {
        Long previous = lastPairRefreshFailureLogMs.get(key);
        if (previous != null && nowMs >= previous && nowMs - previous < PAIR_REFRESH_LOG_THROTTLE_MS) {
            return false;
        }
        lastPairRefreshFailureLogMs.put(key, nowMs);
        return true;
    }

    private static String tokenForComputer(Context context, ComputerDetails computer) {
        if (computer.uuid == null) return null;
        return FileTransferTokenStore.loadToken(context, computer.uuid);
    }

    private static boolean matchesAddress(ComputerDetails computer, String sourceAddress) {
        String normalizedSource = NetHelper.stripIpv6Zone(sourceAddress);
        ComputerDetails.AddressTuple[] addresses = { computer.activeAddress, computer.manualAddress,
                computer.localAddress, computer.remoteAddress, computer.ipv6Address };
        for (ComputerDetails.AddressTuple address : addresses) {
            if (address != null && normalizedSource.equalsIgnoreCase(NetHelper.stripIpv6Zone(address.address))) return true;
        }
        return false;
    }

    private static String fingerprint(String value) {
        try {
            byte[] digest = MessageDigest.getInstance("SHA-256").digest(value.getBytes(StandardCharsets.UTF_8));
            StringBuilder result = new StringBuilder(16);
            for (int i = 0; i < 8; i++) result.append(String.format(java.util.Locale.US, "%02x", digest[i] & 0xff));
            return result.toString();
        } catch (Exception error) { return "unavailable"; }
    }

    static String deviceId(Context context) {
        String existing = cachedDeviceId;
        if (existing != null) return existing;
        synchronized (FileTransferClient.class) {
            if (cachedDeviceId != null) return cachedDeviceId;
            android.content.SharedPreferences saved = context.getApplicationContext()
                    .getSharedPreferences("file_transfer_identity", Context.MODE_PRIVATE);
            String id = saved.getString("id", null);
            if (id == null || id.isEmpty()) {
                if (FileTransferTokenStore.hasAnyToken(context)) {
                    String androidId = Settings.Secure.getString(
                            context.getContentResolver(), Settings.Secure.ANDROID_ID);
                    String cleanId = androidId == null ? "" : androidId.replaceAll("[^A-Za-z0-9_-]", "");
                    if (!cleanId.isEmpty()) {
                        id = "android-" + cleanId;
                    }
                }
                if (id == null || id.isEmpty()) {
                    id = "android-" + java.util.UUID.randomUUID();
                }
                saved.edit().putString("id", id).apply();
            }
            cachedDeviceId = id;
            return id;
        }
    }

    public void pair() throws Exception {
        for (ComputerDetails computer : FileTransferTls.pairedComputers(context)) {
            if (matchesAddress(computer, host)) { pair(computer); return; }
        }
        throw new IOException("请先在 PiuLink 中完成电脑的串流配对");
    }
    public void pair(ComputerDetails computer) throws Exception {
        pair(true, tokenForComputer(context, computer), computer);
    }

    /** Invoked by an explicit host open or share. Passive discovery never requests approval. */
    public void prepareForSending(ComputerDetails computer, Runnable waitingForApproval) throws Exception {
        String saved = tokenForComputer(context, computer);
        try {
            pair(false, saved, computer);
            FileReceiveService.start(context);
        } catch (PairingRejectedException rejected) {
            if (!"pairing_denied".equals(rejected.reason)) throw rejected;
            waitingForApproval.run();
            pair(true, saved, computer);
        }
    }
    static String recoveryHost(String peer, String senderUuid,
                               java.util.function.Function<String, ComputerDetails.AddressTuple> lookup)
            throws IOException {
        if (!ComputerDetails.isLoopbackAddress(peer)) return peer;
        if (senderUuid == null || senderUuid.trim().isEmpty()) throw new IOException("Missing paired sender");
        ComputerDetails.AddressTuple route = lookup.apply(senderUuid);
        if (route == null) throw new IOException("No active tunnel for the paired sender");
        return route.address;
    }

    static String recoverReceiveToken(Context context, String address, ComputerDetails sender) throws Exception {
        // Resolve the verified sender's own tunnel, never the listener's loopback peer.
        address = recoveryHost(address, sender.uuid,
                uuid -> com.limelight.computers.DirectInviteTunnel.preferred(context, uuid));
        try (FileTransferClient client = new FileTransferClient(context, address)) {
            client.pair(false, tokenForComputer(context, sender), sender);
            return client.token;
        }
    }
    private void pair(boolean allowApproval, String knownToken, ComputerDetails computer) throws Exception {
        final String operationId = java.util.UUID.randomUUID().toString().replace("-", "").substring(0, 12);
        final long started = android.os.SystemClock.elapsedRealtime();
        LimeLog.infoEvent("transfer.android.pair_started", "file-transfer", "file transfer pairing started", operationId, LimeLog.fields("interactive", allowApproval));
        synchronized (pairingLockFor(host)) {
            ensureOpen();
            token = knownToken;
            if (computer == null || computer.uuid == null || computer.serverCert == null) throw new IOException("请先完成电脑的串流配对");
            LimeLog.infoEvent("transfer.android.pair_attempt", "file-transfer", "checking saved transfer authorization " +
                            fingerprint(deviceId) + "/" + (token == null ? "none" : fingerprint(token)), operationId,
                    LimeLog.fields("device_fingerprint", fingerprint(deviceId), "token_fingerprint", token == null ? "none" : fingerprint(token)));
            String cleanHost = NetHelper.stripIpv6Zone(host);
            int companionPort = com.limelight.piulink.access.DeviceAccessFlow.companionPort(context, computer.uuid, cleanHost);
            ensureOpen();
            JSONObject json = new JSONObject().put("deviceId", deviceId).put("deviceName", Build.MANUFACTURER + " " + Build.MODEL)
                    .put("refreshOnly", !allowApproval).put("transport", "tls-v2");
            if (token != null) json.put("token", token);

            JSONObject rustParams = new JSONObject();
            rustParams.put("host", cleanHost);
            rustParams.put("port", companionPort);
            rustParams.put("method", "POST");
            rustParams.put("path", "/v1/transfer/pair");
            rustParams.put("body", json.toString());
            rustParams.put("contentType", "application/json; charset=utf-8");
            rustParams.put("serverCertDerB64", android.util.Base64.encodeToString(
                    computer.serverCert.getEncoded(), android.util.Base64.NO_WRAP));

            JSONObject rustResp = com.limelight.piulink.PiuLinkRustBridge.invoke("companionHttpsRequest", rustParams);
            int code = rustResp.optInt("status", 0);
            String respBody = rustResp.optString("body", "");
            if (code == 403) {
                String reason = "unknown";
                try {
                    if (!respBody.isEmpty()) reason = new JSONObject(respBody).optString("error", "unknown");
                } catch (Exception parseError) {
                    com.limelight.LimeLog.warning("FileTransferClient failed to parse 403 error body: " + parseError.getMessage());
                }
                throw new PairingRejectedException(reason);
            }
            if (code != 200) throw new IOException("电脑文件传输服务不可用 (HTTP " + code + ")");
            JSONObject result = new JSONObject(respBody);
            if (!"tls-v2".equals(result.optString("transport")))
                throw new IOException("请更新电脑上的 PiuLink Host，以使用加密文件传输");
            pairedComputer = computer;
            String issued = result.getString("token"); int receivedPort = result.getInt("port");
            int tokenBytes = issued.getBytes(StandardCharsets.UTF_8).length;
            if (tokenBytes < 32 || tokenBytes > 128 || receivedPort < 1 || receivedPort > 65535) throw new IOException("电脑返回了无效的传输参数");
            ensureOpen();
            if (!FileTransferTokenStore.saveToken(context, computer.uuid, host, issued)) throw new IOException("无法保存电脑授权");
            token = issued; port = receivedPort;
            LimeLog.infoEvent("transfer.android.pair_completed", "file-transfer", "file transfer pairing completed", operationId, LimeLog.fields("port", receivedPort, "elapsed_ms", android.os.SystemClock.elapsedRealtime() - started));
            // A refresh is called BY this service. Do not recursively start it again.
            if (allowApproval && Build.VERSION.SDK_INT < Build.VERSION_CODES.M) {
                new android.os.Handler(android.os.Looper.getMainLooper()).post(() ->
                        android.widget.Toast.makeText(context, com.limelight.R.string.transfer_session_only,
                                android.widget.Toast.LENGTH_LONG).show());
            }
            if (allowApproval) FileReceiveService.start(context);
        }
    }

    private static final class PairingRejectedException extends IOException {
        final String reason;
        PairingRejectedException(String reason) {
            super("电脑拒绝了文件传输请求（" + reason + "），请在电脑上确认文件授权");
            this.reason = reason;
        }
    }

    public void send(String name, long size, InputStream input) throws Exception {
        send(name, size, input, null);
    }

    public void send(String name, long size, InputStream input, java.util.function.LongConsumer fileProgress) throws Exception {
        final String operationId = java.util.UUID.randomUUID().toString().replace("-", "").substring(0, 12);
        final long started = android.os.SystemClock.elapsedRealtime();
        ensureOpen(); TransferIo.validateSize(size);
        LimeLog.infoEvent("transfer.android.send_started", "file-transfer", "outgoing file transfer started", operationId, LimeLog.fields("size_bytes", size, "name_length", name == null ? 0 : name.length()));
        if (pairedComputer == null || token == null || port < 1 || port > 65535) throw new IOException("请先完成文件传输配对");
        if (name == null) throw new IOException("文件名或传输授权无效");
        byte[] device = deviceId.getBytes(StandardCharsets.UTF_8), secret = token.getBytes(StandardCharsets.UTF_8), filename = name.getBytes(StandardCharsets.UTF_8);
        if (filename.length < 1 || filename.length > 512 || device.length < 8 || device.length > 128 || secret.length < 32 || secret.length > 128)
            throw new IOException("文件名或传输授权无效");
        String cleanHost = NetHelper.stripIpv6Zone(host);
        try (FileSendService.Lease foreground = FileSendService.begin(context);
             SendPowerLease sendPower = SendPowerLease.acquire(context, watchdog);
             Socket socket = openReceiver(cleanHost, operationId)) {
            synchronized (socketLock) {
                if (cancelled) {
                    try { socket.close(); } catch (IOException ignored) { }
                    throw new InterruptedIOException("传输已取消");
                }
                activeSocket = socket;
            }
            LimeLog.infoEvent("transfer.android.connected", "file-transfer", "connected to file receiver", operationId, LimeLog.fields("port", port));
            socket.setSoTimeout(180000); socket.setTcpNoDelay(true); socket.setKeepAlive(true);
            AtomicLong progress = new AtomicLong(System.nanoTime());
            java.util.concurrent.atomic.AtomicBoolean timedOut = new java.util.concurrent.atomic.AtomicBoolean();
            ScheduledFuture<?> guard = watchdog.scheduleAtFixedRate(() -> {
                if (cancelled) return;
                if (System.nanoTime() - progress.get() > TimeUnit.MINUTES.toNanos(2)) {
                    timedOut.set(true);
                    try { socket.close(); } catch (IOException ignored) { }
                }
            }, 1, 1, TimeUnit.SECONDS);
            try {
                OutputStream output = new BufferedOutputStream(socket.getOutputStream(), 65536);
                ByteBuffer header = ByteBuffer.allocate(22).order(ByteOrder.BIG_ENDIAN);
                header.put("PIULINK1".getBytes(StandardCharsets.US_ASCII)).putShort((short)device.length)
                        .putShort((short)secret.length).putShort((short)filename.length).putLong(size);
                output.write(header.array()); output.write(device); output.write(secret); output.write(filename);
                final long[] lastReport = {0};
                TransferIo.copyExactly(input, output, size, copied -> {
                    long now = System.nanoTime();
                    progress.set(now);
                    if (fileProgress != null && copied < size && now - lastReport[0] >= TimeUnit.MILLISECONDS.toNanos(250)) {
                        lastReport[0] = now;
                        fileProgress.accept(copied);
                    }
                });
                output.flush();
                if (fileProgress != null) fileProgress.accept(size);
                LimeLog.infoEvent("transfer.android.payload_sent", "file-transfer", "file payload sent; waiting for acknowledgement", operationId, LimeLog.fields("size_bytes", size));
                // Saving ACK has its own 3-minute read deadline, not the payload idle deadline.
                guard.cancel(false);
                if (socket.getInputStream().read() != 1) throw new IOException("电脑未返回成功保存确认，请检查 Downloads/PiuLink 后再重试");
                LimeLog.infoEvent("transfer.android.send_completed", "file-transfer", "outgoing file transfer acknowledged", operationId, LimeLog.fields("size_bytes", size, "elapsed_ms", android.os.SystemClock.elapsedRealtime() - started));
            } catch (IOException error) {
                LimeLog.errEvent("transfer.android.send_failed", "file-transfer", "outgoing file transfer failed", error, operationId, LimeLog.fields("size_bytes", size, "timed_out", timedOut.get(), "cancelled", cancelled, "elapsed_ms", android.os.SystemClock.elapsedRealtime() - started));
                if (cancelled) throw new InterruptedIOException("传输已取消");
                if (timedOut.get()) throw new IOException("传输连续 2 分钟没有进展，连接已中止", error);
                throw error;
            } finally { guard.cancel(false); }
        } finally {
            synchronized (socketLock) {
                activeSocket = null;
            }
        }
    }

    private Socket openReceiver(String cleanHost, String operationId) throws Exception {
        if (!InetAddress.getByName(cleanHost).isLoopbackAddress())
            return connectVerified(cleanHost, port, 10000);
        // A loopback invitation represents a particular active QUIC session. :48012
        // on that address belongs to the phone's wildcard incoming-file listener.
        int localPort = port == 48012 ? DirectInviteTunnel.fileTransferPort(cleanHost, pairedComputer.uuid) : 0;
        IOException last = null;
        if (localPort > 0) {
            try {
                Socket socket = connectVerified(cleanHost, localPort, 10000);
                LimeLog.infoEvent("transfer.android.tunnel_connected", "file-transfer",
                        "file receiver authenticated through direct tunnel", operationId, null);
                return socket;
            } catch (IOException unavailable) { last = unavailable; }
        }
        // Older hosts reject this new QUIC target. Only try saved routes before
        // opening the file stream, and verify the same pinned certificate on each.
        java.util.Set<String> direct = new java.util.LinkedHashSet<>();
        java.util.List<ComputerDetails.AddressTuple> saved = new java.util.ArrayList<>(
                java.util.Arrays.asList(pairedComputer.localAddress, pairedComputer.activeAddress,
                        pairedComputer.manualAddress, pairedComputer.ipv6Address, pairedComputer.remoteAddress));
        saved.addAll(ConnectionHistory.savedEndpoints(context, pairedComputer.uuid));
        for (ComputerDetails.AddressTuple address : saved)
            if (address != null && address.address != null) direct.add(NetHelper.stripIpv6Zone(address.address));
        java.util.List<String> candidates = new java.util.ArrayList<>();
        for (String address : direct) {
            try {
                InetAddress target = InetAddress.getByName(address);
                if (!target.isLoopbackAddress() && !target.isAnyLocalAddress()) {
                    candidates.add(address);
                }
            } catch (IOException unavailable) { last = unavailable; }
        }
        if (!candidates.isEmpty()) {
            ExecutorService probePool = Executors.newFixedThreadPool(Math.min(4, candidates.size()));
            CompletionService<Socket> cs = new ExecutorCompletionService<>(probePool);
            java.util.List<Future<Socket>> futures = new java.util.ArrayList<>(candidates.size());
            final Object raceLock = new Object();
            final java.util.List<Socket> openedSockets = new java.util.ArrayList<>();
            final boolean[] raceClosed = {false};
            Socket winner = null;
            try {
                for (String address : candidates) {
                    futures.add(cs.submit(() -> {
                        ensureOpen();
                        Socket s = connectVerified(address, port, 2500);
                        boolean shouldClose;
                        synchronized (raceLock) {
                            shouldClose = raceClosed[0];
                            if (!shouldClose) {
                                openedSockets.add(s);
                            }
                        }
                        if (shouldClose) {
                            try { s.close(); } catch (IOException ignored) { }
                            return null;
                        }
                        return s;
                    }));
                }
                long deadline = android.os.SystemClock.elapsedRealtime() + 4000;
                for (int i = 0; i < futures.size(); i++) {
                    ensureOpen();
                    long rem = deadline - android.os.SystemClock.elapsedRealtime();
                    if (rem <= 0) break;
                    Future<Socket> done = cs.poll(rem, TimeUnit.MILLISECONDS);
                    if (done == null) break;
                    try {
                        Socket candidate = done.get();
                        if (candidate == null) continue;
                        winner = candidate;
                        synchronized (socketLock) {
                            if (cancelled) {
                                try { winner.close(); } catch (IOException ignored) { }
                                throw new InterruptedIOException("传输已取消");
                            }
                            activeSocket = winner;
                        }
                        for (Future<Socket> f : futures) {
                            if (f != done) f.cancel(true);
                        }
                        LimeLog.infoEvent("transfer.android.direct_fallback", "file-transfer",
                                "file receiver authenticated on saved host address", operationId, null);
                        return winner;
                    } catch (ExecutionException ex) {
                        if (ex.getCause() instanceof IOException) {
                            last = (IOException) ex.getCause();
                        }
                    }
                }
            } finally {
                java.util.List<Socket> toClose;
                synchronized (raceLock) {
                    raceClosed[0] = true;
                    toClose = new java.util.ArrayList<>(openedSockets);
                    openedSockets.clear();
                }
                for (Socket s : toClose) {
                    if (s != winner) {
                        try { s.close(); } catch (IOException ignored) { }
                    }
                }
                for (Future<Socket> f : futures) f.cancel(true);
                probePool.shutdownNow();
            }
        }
        ensureOpen();
        throw new IOException("无法通过直连隧道或已保存地址连接文件接收服务，请更新电脑上的 PiuLink 后重试", last);
    }

    private Socket connectVerified(String address, int targetPort, int timeout) throws Exception {
        Network network = NetHelper.getBindableLocalNetworkForAddress(context, address);
        for (;;) {
            Socket transport = new Socket();
            synchronized (socketLock) {
                if (cancelled) {
                    try { transport.close(); } catch (IOException ignored) { }
                    throw new InterruptedIOException("传输已取消");
                }
                inFlightSockets.add(transport);
            }
            Socket verified = null;
            try {
                ensureOpen();
                if (network != null) network.bindSocket(transport);
                transport.connect(new InetSocketAddress(address, targetPort), timeout);
                transport.setSoTimeout(timeout);
                verified = FileTransferTls.handshake(context, transport,
                        java.util.Collections.singletonList(pairedComputer), true);
                synchronized (socketLock) {
                    if (cancelled) {
                        try { verified.close(); } catch (IOException ignored) { }
                        try { transport.close(); } catch (IOException ignored) { }
                        throw new InterruptedIOException("传输已取消");
                    }
                    inFlightSockets.add(verified);
                }
                verified.setSoTimeout(DEFAULT_TRANSFER_SO_TIMEOUT_MS);
                return verified;
            } catch (Exception failure) {
                synchronized (socketLock) {
                    inFlightSockets.remove(transport);
                    if (verified != null) {
                        inFlightSockets.remove(verified);
                    }
                }
                if (verified != null) {
                    try { verified.close(); } catch (IOException ignored) { }
                }
                try { transport.close(); } catch (IOException ignored) { }
                if (network == null || cancelled || (!(failure instanceof SecurityException)
                        && (!(failure instanceof IOException) || !NetHelper.isNetworkBindingDenied(failure)))) throw failure;
                NetHelper.noteDirectNetworkBindingDenied(network);
                network = null;
            } finally {
                if (verified != null) {
                    synchronized (socketLock) {
                        inFlightSockets.remove(transport);
                        inFlightSockets.remove(verified);
                    }
                }
            }
        }
    }

    private void ensureOpen() throws InterruptedIOException {
        if (cancelled || Thread.currentThread().isInterrupted()) throw new InterruptedIOException("传输已取消");
    }
    @Override public void close() {
        cancelled = true;
        Socket currentActive;
        java.util.List<Socket> pendingSockets;
        synchronized (socketLock) {
            currentActive = activeSocket;
            activeSocket = null;
            pendingSockets = new java.util.ArrayList<>(inFlightSockets);
            inFlightSockets.clear();
        }
        if (currentActive != null) {
            try { currentActive.close(); } catch (IOException ignored) { }
        }
        for (Socket s : pendingSockets) {
            if (s != null && s != currentActive) {
                try { s.close(); } catch (IOException ignored) { }
            }
        }
        HttpURLConnection connection = activePairing;
        if (connection != null) connection.disconnect();
    }
}
