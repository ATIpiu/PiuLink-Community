package com.limelight.piulink.transfer;

import android.app.*;
import android.content.*;
import android.content.pm.ServiceInfo;
import android.net.Uri;
import android.os.*;
import android.provider.MediaStore;
import android.webkit.MimeTypeMap;
import com.limelight.R;
import java.io.*;
import java.net.*;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.concurrent.*;
import com.limelight.LimeLog;

/** Receives files from previously approved computers without involving SSH. */
public final class FileReceiveService extends Service {
    private static final String CHANNEL = "piulink-files";
    private static final int PORT = 48012;
    private static final int LISTENER_ERROR_NOTIFICATION = 48013;
    private volatile ServerSocket listener;
    private final Object lifecycle = new Object();
    private volatile boolean stopping;
    private final Handler main = new Handler(Looper.getMainLooper());
    private android.net.ConnectivityManager connectivity;
    private android.net.ConnectivityManager.NetworkCallback networkCallback;
    private final Runnable refreshAddress = () -> FileTransferClient.refreshKnownPairings(this, true);
    private android.net.wifi.WifiManager.WifiLock wifiLock;
    private final ExecutorService workers = Executors.newFixedThreadPool(8);
    private final ScheduledExecutorService deadlines = Executors.newSingleThreadScheduledExecutor();
    private final java.util.Set<Socket> clients = java.util.Collections.newSetFromMap(new ConcurrentHashMap<>());
    private final ConcurrentHashMap<String, java.util.concurrent.atomic.AtomicInteger> clientsPerIp = new ConcurrentHashMap<>();
    private static volatile FileReceiveService activeInstance;
    private static volatile boolean appInForeground;
    private static final java.util.concurrent.atomic.AtomicBoolean deferredStart =
            new java.util.concurrent.atomic.AtomicBoolean();
    private static final java.util.concurrent.atomic.AtomicInteger nextNotifyReqCode =
            new java.util.concurrent.atomic.AtomicInteger(49000);
    private static final int MAX_CONCURRENT_CLIENTS = 8;
    private static final int MAX_CONCURRENT_PER_IP = 2;
    private static final int AUTH_HEADER_TIMEOUT_MS = 10_000;
    private static final long MIN_FREE_SPACE_HEADROOM_BYTES = 100L * 1024L * 1024L;

    public static void setAppInForeground(boolean inForeground) {
        appInForeground = inForeground;
    }

    public static void onAppResumed(Activity activity) {
        appInForeground = true;
        if (activity == null || activity.isFinishing() || activity.isDestroyed()) return;
        Context appCtx = activity.getApplicationContext();
        android.content.SharedPreferences prefs = appCtx.getSharedPreferences("file_transfer", Context.MODE_PRIVATE);
        if (prefs.getBoolean("receiver_deferred_on_boot", false)) {
            prefs.edit().remove("receiver_deferred_on_boot").apply();
        }
        start(activity);
    }

    private static boolean canStartForegroundNow(Context context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return true;
        boolean activityForeground = appInForeground;
        if (!activityForeground && context instanceof Activity) {
            Activity act = (Activity) context;
            activityForeground = !act.isFinishing() && !act.isDestroyed();
        }
        if (!activityForeground) return false;
        try {
            ActivityManager.RunningAppProcessInfo info = new ActivityManager.RunningAppProcessInfo();
            ActivityManager.getMyMemoryState(info);
            return info.importance <= ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND;
        } catch (RuntimeException ignored) {
            return activityForeground;
        }
    }

    private void requestRefreshPairings() {
        synchronized (lifecycle) {
            if (stopping || listener == null) return;
            main.removeCallbacks(refreshAddress);
            main.post(refreshAddress);
        }
    }

    public static void start(Context context) {
        if (context == null) return;
        // A paired streaming identity is enough to request a transfer token.
        // Start the receiver on the first launch after pairing or loss of its cache.
        if (!FileTransferTokenStore.hasAnyToken(context) &&
                FileTransferTls.pairedComputers(context).isEmpty()) return;
        FileReceiveService running = activeInstance;
        if (running != null && !running.stopping && running.listener != null) {
            deferredStart.set(false);
            running.requestRefreshPairings();
            return;
        }
        if (!canStartForegroundNow(context)) {
            deferredStart.set(true);
            LimeLog.info("FileReceiveService: deferring foreground service start until app resumes");
            return;
        }
        try {
            Context app = context.getApplicationContext();
            Intent service = new Intent(app, FileReceiveService.class);
            if (Build.VERSION.SDK_INT >= 26) app.startForegroundService(service); else app.startService(service);
            deferredStart.set(false);
        } catch (IllegalStateException | SecurityException e) {
            deferredStart.set(true);
            LimeLog.warning("FileReceiveService: foreground start blocked (" + e.getClass().getSimpleName()
                    + "), deferred until next resume");
        } catch (RuntimeException e) {
            LimeLog.errEvent("transfer.android.receiver_start_failed", "file-transfer", "file receiver service start failed", e, null, null);
        }
    }
    private NotificationManager notifications() {
        return (NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE);
    }

    private Notification notification(String text) {
        Notification.Builder builder = Build.VERSION.SDK_INT >= 26 ? new Notification.Builder(this, CHANNEL) : new Notification.Builder(this);
        builder.setSmallIcon(android.R.drawable.stat_sys_download_done).setContentTitle("PiuLink 文件传输").setContentText(text);
        Intent launch = getPackageManager().getLaunchIntentForPackage(getPackageName());
        if (launch != null) builder.setContentIntent(PendingIntent.getActivity(this, 48012, launch,
                Build.VERSION.SDK_INT >= 23 ? PendingIntent.FLAG_IMMUTABLE : 0));
        return builder.build();
    }
    private boolean ensureForeground() {
        if (Build.VERSION.SDK_INT >= 26)
            notifications().createNotificationChannel(new NotificationChannel(CHANNEL, "文件传输", NotificationManager.IMPORTANCE_LOW));
        String statusText = getString(listener != null ? R.string.file_receiver_ready : R.string.file_receiver_starting);
        Notification current = notification(statusText);
        try {
            if (Build.VERSION.SDK_INT >= 29) startForeground(PORT, current, ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE);
            else startForeground(PORT, current);
            return true;
        } catch (IllegalStateException | SecurityException unavailable) {
            stopping = true;
            deferredStart.set(true);
            LimeLog.warning("Could not promote the file receiver to foreground: " + unavailable.getClass().getSimpleName());
            stopSelf();
            return false;
        }
    }
    @Override public void onCreate() {
        super.onCreate();
        if (!ensureForeground()) return;
        activeInstance = this;
        android.net.wifi.WifiManager wifi = (android.net.wifi.WifiManager)getApplicationContext().getSystemService(Context.WIFI_SERVICE);
        if (wifi != null) {
            int wifiMode = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q
                    ? android.net.wifi.WifiManager.WIFI_MODE_FULL_LOW_LATENCY
                    : android.net.wifi.WifiManager.WIFI_MODE_FULL_HIGH_PERF;
            wifiLock = wifi.createWifiLock(wifiMode, "PiuLink:FileReceiver");
            wifiLock.setReferenceCounted(false);
            // Acquire only for authorized transfers, not for the lifetime of the service.
        }
        connectivity = (android.net.ConnectivityManager)getSystemService(Context.CONNECTIVITY_SERVICE);
        if (connectivity != null) {
            networkCallback = new android.net.ConnectivityManager.NetworkCallback() {
                private void changed() {
                    synchronized (lifecycle) {
                        if (stopping || listener == null) return;
                        main.removeCallbacks(refreshAddress);
                        main.postDelayed(refreshAddress, 2000); // Coalesce route changes, then publish the new LAN/Tailscale address.
                    }
                }
                @Override public void onAvailable(android.net.Network network) { changed(); }
                @Override public void onLost(android.net.Network network) { changed(); }
                @Override public void onLinkPropertiesChanged(android.net.Network network, android.net.LinkProperties properties) { changed(); }
            };
            try {
                connectivity.registerNetworkCallback(new android.net.NetworkRequest.Builder()
                        .addCapability(android.net.NetworkCapabilities.NET_CAPABILITY_INTERNET)
                        .removeCapability(android.net.NetworkCapabilities.NET_CAPABILITY_NOT_VPN).build(), networkCallback);
            } catch (RuntimeException error) { networkCallback = null; LimeLog.errEvent("transfer.android.network_callback_failed", "file-transfer", "network refresh callback unavailable", error, null, null); }
        }
        new Thread(this::listen, "PiuLink file receiver").start();
    }

    private void listen() {
        for (int attempt = 0; !stopping; attempt++) {
            try (ServerSocket server = new ServerSocket()) {
                synchronized (lifecycle) {
                    if (stopping) return;
                    server.setReuseAddress(true);
                    server.bind(new InetSocketAddress(PORT));
                    listener = server;
                    NotificationManager manager = notifications();
                    manager.cancel(LISTENER_ERROR_NOTIFICATION);
                    manager.notify(PORT, notification(getString(R.string.file_receiver_ready)));
                    main.post(refreshAddress);
                }
                while (!stopping) {
                    Socket socket = server.accept();
                    String remoteIp = socket.getInetAddress() != null
                            ? socket.getInetAddress().getHostAddress() : "";
                    synchronized (lifecycle) {
                        if (stopping || clients.size() >= MAX_CONCURRENT_CLIENTS) {
                            socket.close();
                            continue;
                        }
                        java.util.concurrent.atomic.AtomicInteger ipCount = clientsPerIp.computeIfAbsent(
                                remoteIp, ignored -> new java.util.concurrent.atomic.AtomicInteger());
                        if (ipCount.get() >= MAX_CONCURRENT_PER_IP) {
                            socket.close();
                            continue;
                        }
                        ipCount.incrementAndGet();
                        clients.add(socket);
                        try { workers.execute(() -> receive(socket, remoteIp)); }
                        catch (RejectedExecutionException error) {
                            clients.remove(socket);
                            if (ipCount.decrementAndGet() <= 0) clientsPerIp.remove(remoteIp, ipCount);
                            socket.close();
                        }
                    }
                }
                return;
            } catch (IOException error) {
                boolean bindFailed = error instanceof BindException;
                if (bindFailed && attempt < 3 && !stopping) {
                    SystemClock.sleep(250L << attempt);
                    continue;
                }
                synchronized (lifecycle) {
                    if (stopping) return;
                    listener = null;
                    LimeLog.errEvent("transfer.android.listener_failed", "file-transfer", "file receiver cannot listen or accept", error, null, LimeLog.fields("port", PORT));
                    int message = bindFailed ? R.string.file_receiver_port_busy : R.string.file_receiver_unavailable;
                    notifications().notify(LISTENER_ERROR_NOTIFICATION, notification(getString(message)));
                    stopSelf();
                }
                return;
            }
        }
    }

    @Override public int onStartCommand(Intent intent, int flags, int id) {
        if (!ensureForeground() || stopping) {
            stopSelfResult(id);
            return START_NOT_STICKY;
        }
        // Re-pairing with the existing token is silent and updates the Host's saved peer
        // address. This is required after Wi-Fi, DHCP, or Tailscale changes.
        if (listener != null) FileTransferClient.refreshKnownPairings(this);
        return START_NOT_STICKY;
    }
    @Override public IBinder onBind(Intent intent) { return null; }

    private static String mimeType(String name) {
        int dot = name.lastIndexOf('.');
        String type = dot < 0 ? null : MimeTypeMap.getSingleton().getMimeTypeFromExtension(
                name.substring(dot + 1).toLowerCase(java.util.Locale.ROOT));
        return type == null ? "application/octet-stream" : type;
    }

    @SuppressWarnings("deprecation")
    private void notifySaved(Uri uri, File legacyFile, String name, String type, boolean acknowledged) {
        if (legacyFile != null) {
            name = legacyFile.getName();
            if (legacyFile.length() == 0) {
                Notification.Builder builder = Build.VERSION.SDK_INT >= 26 ?
                        new Notification.Builder(this, CHANNEL) : new Notification.Builder(this);
                builder.setSmallIcon(android.R.drawable.stat_sys_download_done).setContentTitle(name)
                        .setContentText(getString(acknowledged ? R.string.received_file_open : R.string.received_file_ack_lost))
                        .setOnlyAlertOnce(true).setAutoCancel(true);
                notifications().notify(legacyFile.getAbsolutePath(), 48013, builder.build());
                return;
            }
            DownloadManager manager = (DownloadManager) getSystemService(DOWNLOAD_SERVICE);
            long id = manager.addCompletedDownload(name, name, false, type, legacyFile.getAbsolutePath(),
                    legacyFile.length(), false);
            uri = manager.getUriForDownloadedFile(id);
        }
        if (uri == null) throw new IllegalStateException("Missing committed download URI");
        Intent open = new Intent(this, OpenReceivedFileActivity.class).setDataAndType(uri, type);
        int reqCode = nextNotifyReqCode.getAndIncrement();
        PendingIntent action = PendingIntent.getActivity(this, reqCode, open,
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        Notification.Builder builder = Build.VERSION.SDK_INT >= 26 ?
                new Notification.Builder(this, CHANNEL) : new Notification.Builder(this);
        builder.setSmallIcon(android.R.drawable.stat_sys_download_done).setContentTitle(name)
                .setContentText(getString(acknowledged ? R.string.received_file_open : R.string.received_file_ack_lost))
                .setContentIntent(action).setOnlyAlertOnce(true).setAutoCancel(true);
        notifications().notify(uri.toString(), 48013, builder.build());
    }

    private void receive(Socket socket, String remoteIp) {
        Uri pending = null; File temporary = null;
        Uri savedUri = null;
        File savedLegacyFile = null;
        String savedName = null;
        String savedType = null;
        boolean acknowledged = false;
        PowerManager.WakeLock transferWake = null;
        boolean authorized = false;
        boolean committed = false;
        String stage = "header";
        String operationId = java.util.UUID.randomUUID().toString().replace("-", "").substring(0, 12);
        long started = android.os.SystemClock.elapsedRealtime();
        long expectedBytes = -1L;
        LimeLog.infoEvent("transfer.android.receive_started", "file-transfer", "incoming file transfer started", operationId, null);
        Socket connection = socket;
        ScheduledFuture<?> headerDeadline = null;
        try {
            headerDeadline = deadlines.schedule(() -> { try { socket.close(); } catch (IOException ignored) { } },
                    AUTH_HEADER_TIMEOUT_MS, TimeUnit.MILLISECONDS);
            // Tailscale routes and phones waking from doze can pause an otherwise healthy
            // transfer. Keep reads bounded, but don't abort a valid payload after 30 seconds.
            connection.setKeepAlive(true);
            connection.setTcpNoDelay(true);
            connection.setSoTimeout(AUTH_HEADER_TIMEOUT_MS); // Short unauthenticated handshake timeout.
            final long headerStarted = SystemClock.elapsedRealtime();
            int firstByte = socket.getInputStream().read();
            if (firstByte == -1) {
                LimeLog.debugEvent("transfer.android.receive_probe_ignored", "file-transfer",
                        "ignored empty TCP probe on file receiver", operationId,
                        LimeLog.fields("remote_loopback", socket.getInetAddress() != null && socket.getInetAddress().isLoopbackAddress()));
                return;
            }
            if (!isTlsHandshakeRecordByte(firstByte)) {
                LimeLog.debugEvent("transfer.android.receive_probe_ignored", "file-transfer",
                        "ignored non-TLS probe on file receiver", operationId,
                        LimeLog.fields("first_byte", firstByte,
                                "remote_loopback", socket.getInetAddress() != null && socket.getInetAddress().isLoopbackAddress()));
                return;
            }
            java.io.ByteArrayInputStream consumed = new java.io.ByteArrayInputStream(new byte[] { (byte) firstByte });
            java.util.List<com.limelight.nvstream.http.ComputerDetails> computers = FileTransferTls.pairedComputers(this);
            javax.net.ssl.SSLSocket tls = FileTransferTls.handshake(this, socket, consumed, computers, false);
            connection = tls;
            com.limelight.nvstream.http.ComputerDetails sender = FileTransferTls.peer(computers,
                    (java.security.cert.X509Certificate)tls.getSession().getPeerCertificates()[0]);
            DataInputStream input = new DataInputStream(new BufferedInputStream(connection.getInputStream()));
            byte[] magic = new byte[8]; input.readFully(magic);
            if (!java.util.Arrays.equals(magic, "PIULINK1".getBytes(StandardCharsets.US_ASCII))) throw new IOException("Invalid protocol");
            int deviceLength = input.readUnsignedShort(), tokenLength = input.readUnsignedShort(), nameLength = input.readUnsignedShort();
            long size = input.readLong();
            expectedBytes = size;
            if (deviceLength < 8 || deviceLength > 128 || tokenLength < 32 || tokenLength > 128 || nameLength < 1 || nameLength > 512 || size < 0 || size > 2147483648L) throw new IOException("Invalid header");
            String device = readText(input, deviceLength), token = readText(input, tokenLength), name = readText(input, nameLength);
            if (!device.equals(FileTransferClient.deviceId(this))) throw new IOException("Wrong device");
            if (SystemClock.elapsedRealtime() - headerStarted > AUTH_HEADER_TIMEOUT_MS) throw new IOException("Handshake timeout");
            headerDeadline.cancel(false);
            String savedToken = FileTransferTokenStore.loadToken(this, sender.uuid);
            byte[] wireToken = token.getBytes(StandardCharsets.UTF_8);
            if (savedToken == null || !MessageDigest.isEqual(wireToken, savedToken.getBytes(StandardCharsets.UTF_8))) {
                // The TLS peer has already matched this paired host. Refresh via
                // its pinned companion endpoint and still require the wire token to match.
                savedToken = FileTransferClient.recoverReceiveToken(
                        this, com.limelight.utils.NetHelper.stripIpv6Zone(socket.getInetAddress().getHostAddress()), sender);
            }
            if (savedToken == null || !MessageDigest.isEqual(wireToken,
                    savedToken.getBytes(StandardCharsets.UTF_8))) throw new IOException("电脑的文件传输授权不匹配");
            stage = "authorized"; LimeLog.infoEvent("transfer.android.authorized", "file-transfer",
                    "incoming file transfer authorized", operationId, LimeLog.fields("size_bytes", size));
            authorized = true;
            ensureEnoughFreeSpace(size);
            connection.setSoTimeout(120000);
            name = TransferIo.safeName(name);
            savedName = name;
            savedType = mimeType(name);
            transferWake = ((PowerManager)getSystemService(Context.POWER_SERVICE))
                    .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "PiuLink:FileReceive");
            transferWake.setReferenceCounted(false);
            transferWake.acquire(10 * 60 * 1000L);
            synchronized (lifecycle) { if (stopping) throw new IOException("Receiver stopped"); if (wifiLock != null) wifiLock.acquire(); }
            OutputStream output;
            File destination = null;
            if (Build.VERSION.SDK_INT >= 29) {
                ContentValues values = new ContentValues();
                values.put(MediaStore.Downloads.DISPLAY_NAME, name); values.put(MediaStore.Downloads.MIME_TYPE, savedType);
                values.put(MediaStore.Downloads.RELATIVE_PATH, "Download/PiuLink"); values.put(MediaStore.Downloads.IS_PENDING, 1);
                stage = "insert"; LimeLog.debugEvent("transfer.android.storage_insert", "file-transfer", "creating pending MediaStore item", operationId, null);
                pending = getContentResolver().insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values);
                if (pending == null) throw new IOException("Cannot create download");
                stage = "open"; LimeLog.debugEvent("transfer.android.storage_open", "file-transfer", "opening destination stream", operationId, null);
                output = getContentResolver().openOutputStream(pending, "w");
            } else {
                File folder = new File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), "PiuLink");
                if (!folder.isDirectory() && !folder.mkdirs()) throw new IOException("Cannot create download folder");
                destination = new File(folder, name); // The actual unique destination is selected at commit time.
                temporary = File.createTempFile(".piulink-", ".tmp", folder); output = new FileOutputStream(temporary);
            }
            if (output == null) throw new IOException("Cannot open download");
            stage = "copy"; LimeLog.infoEvent("transfer.android.payload_started", "file-transfer", "receiving file payload", operationId, LimeLog.fields("size_bytes", size));
            MessageDigest digest = MessageDigest.getInstance("SHA-256");
            try (OutputStream saved = new java.security.DigestOutputStream(output, digest)) {
                PowerManager.WakeLock wake = transferWake;
                final long payloadStarted = SystemClock.elapsedRealtime();
                final long[] renewed = { payloadStarted };
                TransferIo.copyExactly(input, saved, size, copied -> {
                    long now = SystemClock.elapsedRealtime();
                    if (now - payloadStarted > 60 * 60 * 1000L) throw new TransferDeadlineException();
                    if (now - renewed[0] > 5 * 60 * 1000L) { wake.acquire(10 * 60 * 1000L); renewed[0] = now; }
                });
                saved.flush();
            }
            byte[] hash = digest.digest();
            if (Build.VERSION.SDK_INT >= 29) {
                stage = "publish";
                synchronized (commitLock) {
                    Uri existing = findPublished(name, size, hash);
                    if (existing != null) {
                        if (getContentResolver().delete(pending, null, null) != 1) throw new IOException("Cannot discard duplicate download");
                        savedUri = existing;
                    } else {
                        ContentValues complete = new ContentValues();
                        complete.put(MediaStore.Downloads.IS_PENDING, 0);
                        if (getContentResolver().update(pending, complete, null, null) != 1) throw new IOException("Cannot finish download");
                        savedUri = pending;
                    }
                    pending = null;
                }
            } else {
                savedLegacyFile = commitLegacy(temporary, destination, hash);
                temporary = null;
            }
            committed = true;
            stage = "ack"; LimeLog.infoEvent("transfer.android.committed", "file-transfer", "file committed locally; sending acknowledgement", operationId, LimeLog.fields("size_bytes", size));
            OutputStream acknowledgement = connection.getOutputStream();
            acknowledgement.write(1);
            acknowledgement.flush();
            acknowledged = true;
            LimeLog.infoEvent("transfer.android.receive_completed", "file-transfer", "file transfer completed and acknowledged", operationId, LimeLog.fields("size_bytes", size, "elapsed_ms", android.os.SystemClock.elapsedRealtime() - started));
        } catch (Exception e) {
            if (!authorized && "header".equals(stage) && isBenignTlsProbeFailure(e)) {
                LimeLog.debugEvent("transfer.android.receive_probe_ignored", "file-transfer",
                        "ignored empty or non-TLS probe during handshake", operationId,
                        LimeLog.fields("error", e.getClass().getSimpleName(),
                                "remote_loopback", socket.getInetAddress() != null && socket.getInetAddress().isLoopbackAddress()));
                return;
            }
            LimeLog.errEvent("transfer.android.receive_failed", "file-transfer", "file receive failed", e, operationId, LimeLog.fields("stage", stage, "expected_bytes", expectedBytes, "committed", committed, "elapsed_ms", android.os.SystemClock.elapsedRealtime() - started));
            if (authorized && !committed) {
                // Once committed, never claim a storage failure. A lost ACK means an unknown outcome to the sender.
                try { connection.getOutputStream().write(0); connection.getOutputStream().flush(); } catch (IOException ignored) { }
                notifications().notify(48013, notification("文件接收失败（" + stage + "），请检查空间、权限和网络后重试。"));
            }
        }
        finally {
            if (headerDeadline != null) headerDeadline.cancel(false);
            if (connection != socket) try { connection.close(); } catch (IOException ignored) { }
            try { socket.close(); } catch (IOException ignored) { }
            synchronized (lifecycle) {
                clients.remove(socket);
                java.util.concurrent.atomic.AtomicInteger ipCount = clientsPerIp.get(remoteIp);
                if (ipCount != null && ipCount.decrementAndGet() <= 0) {
                    clientsPerIp.remove(remoteIp, ipCount);
                }
                if (clients.isEmpty() && wifiLock != null && wifiLock.isHeld()) wifiLock.release();
            }
            if (transferWake != null && transferWake.isHeld()) transferWake.release();
            try {
                if (pending != null) getContentResolver().delete(pending, null, null);
                if (temporary != null && temporary.exists()) temporary.delete();
            } catch (RuntimeException cleanupError) { LimeLog.errEvent("transfer.android.cleanup_failed", "file-transfer", "incomplete download cleanup failed", cleanupError, operationId, null); }
            if (committed) {
                try { notifySaved(savedUri, savedLegacyFile, savedName, savedType, acknowledged); }
                catch (RuntimeException error) { LimeLog.errEvent("transfer.android.notification_failed", "file-transfer", "could not post saved file notification", error, operationId, null); }
            }
        }
    }
    static boolean isTlsHandshakeRecordByte(int firstByte) {
        return firstByte == 0x16;
    }

    static boolean isBenignTlsProbeFailure(Throwable error) {
        Throwable cursor = error;
        int depth = 0;
        while (cursor != null && depth < 6) {
            if (cursor instanceof java.io.EOFException) {
                return true;
            }
            String msg = cursor.getMessage();
            if (msg != null) {
                String lower = msg.toLowerCase(java.util.Locale.ROOT);
                if (lower.contains("unable to parse tls packet header")
                        || lower.contains("connection closed by peer")
                        || lower.contains("unexpected end of file")
                        || lower.contains("remote host terminated the handshake")) {
                    return true;
                }
            }
            cursor = cursor.getCause();
            depth++;
        }
        return false;
    }

    private void ensureEnoughFreeSpace(long fileBytes) throws IOException {
        File targetDir = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS);
        if (targetDir == null || !targetDir.exists()) {
            targetDir = getFilesDir();
        }
        if (targetDir == null) return;
        try {
            StatFs stats = new StatFs(targetDir.getAbsolutePath());
            long available = stats.getAvailableBytes();
            long required = fileBytes + MIN_FREE_SPACE_HEADROOM_BYTES;
            if (available < required) {
                throw new IOException("手机可用存储空间不足（需要至少 "
                        + android.text.format.Formatter.formatFileSize(this, required) + "）");
            }
        } catch (IllegalArgumentException ignored) {
        }
    }

    private static String readText(DataInputStream input, int length) throws IOException {
        byte[] bytes = new byte[length]; input.readFully(bytes); return new String(bytes, StandardCharsets.UTF_8);
    }
    private static final Object commitLock = new Object();

    private byte[] hashFile(InputStream source) throws IOException {
        try (InputStream stream = source) {
            if (stream == null) throw new FileNotFoundException();
            MessageDigest digest;
            try { digest = MessageDigest.getInstance("SHA-256"); }
            catch (java.security.NoSuchAlgorithmException e) { throw new AssertionError(e); }
            byte[] bytes = new byte[65536];
            int count;
            while ((count = stream.read(bytes)) != -1) {
                if (stopping) throw new InterruptedIOException("service stopping");
                digest.update(bytes, 0, count);
            }
            return digest.digest();
        }
    }

    @android.annotation.TargetApi(29)
    private Uri findPublished(String name, long size, byte[] hash) throws IOException {
        Uri downloads = MediaStore.Downloads.EXTERNAL_CONTENT_URI;
        String[] columns = {MediaStore.Downloads._ID, MediaStore.Downloads.DISPLAY_NAME};
        int dot = name.lastIndexOf('.');
        String stem = dot > 0 ? name.substring(0, dot) : name;
        String ext = dot > 0 ? name.substring(dot) : "";
        java.util.regex.Pattern numbered = java.util.regex.Pattern.compile(java.util.regex.Pattern.quote(stem)
                + " \\(\\d+\\)" + java.util.regex.Pattern.quote(ext));
        try (android.database.Cursor rows = getContentResolver().query(downloads, columns,
                "relative_path=? AND is_pending=0 AND _size=?", new String[]{"Download/PiuLink/", Long.toString(size)}, null)) {
            while (rows != null && rows.moveToNext()) {
                String candidate = rows.getString(1);
                if (!name.equals(candidate) && (candidate == null || !numbered.matcher(candidate).matches())) continue;
                Uri item = ContentUris.withAppendedId(downloads, rows.getLong(0));
                try {
                    if (MessageDigest.isEqual(hash, hashFile(getContentResolver().openInputStream(item)))) return item;
                } catch (FileNotFoundException ignored) { /* Deleted after the query. */ }
            }
        }
        return null;
    }

    private File commitLegacy(File temporary, File wanted, byte[] hash) throws IOException {
        for (int index = 0; index < 10000; index++) {
            File destination = index == 0 ? wanted : new File(wanted.getParentFile(), index + "-" + wanted.getName());
            if (destination.isFile() && destination.length() == temporary.length()) {
                try {
                    if (MessageDigest.isEqual(hash, hashFile(new FileInputStream(destination)))) {
                        synchronized (commitLock) {
                            if (destination.isFile() && destination.length() == temporary.length()) {
                                if (!temporary.delete()) throw new IOException("Cannot discard duplicate download");
                                return destination;
                            }
                        }
                    }
                } catch (FileNotFoundException ignored) { /* Deleted concurrently. */ }
            }
            if (Build.VERSION.SDK_INT >= 26) {
                try { java.nio.file.Files.move(temporary.toPath(), destination.toPath()); return destination; }
                catch (java.nio.file.FileAlreadyExistsException collision) { continue; }
            } else {
                synchronized (commitLock) {
                    // Legacy root flavor: synchronized prevents collisions between this service's receive workers.
                    // Android <26 has no NIO no-replace move; external-app races remain unsupported.
                    if (destination.exists()) continue;
                    if (temporary.renameTo(destination)) return destination;
                    throw new IOException("Cannot finish download");
                }
            }
        }
        throw new IOException("Too many files with this name");
    }
    private static final class TransferDeadlineException extends RuntimeException {
        TransferDeadlineException() { super("Transfer exceeded one hour"); }
    }
    @Override public void onDestroy() {
        if (activeInstance == this) {
            activeInstance = null;
        }
        synchronized (lifecycle) {
            stopping = true;
            main.removeCallbacks(refreshAddress);
            try { if (listener != null) listener.close(); } catch (IOException ignored) { }
            for (Socket socket : clients) try { socket.close(); } catch (IOException ignored) { }
            workers.shutdownNow();
            deadlines.shutdownNow();
            if (wifiLock != null && wifiLock.isHeld()) wifiLock.release();
        }
        if (networkCallback != null && connectivity != null)
            try { connectivity.unregisterNetworkCallback(networkCallback); } catch (RuntimeException ignored) { }
        super.onDestroy();
    }
}
