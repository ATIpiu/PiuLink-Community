package com.limelight.computers;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.LinkProperties;
import com.limelight.piulink.NativeTunnel;
import com.limelight.piulink.NativeTunnel.Session;
import com.limelight.utils.NetHelper;
import android.os.SystemClock;
import android.util.Base64;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.PlatformBinding;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.ComputerDetails.AddressTuple;
import com.limelight.nvstream.http.LimelightCryptoProvider;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.http.PairingManager;
import org.json.JSONObject;
import org.json.JSONException;
import org.xmlpull.v1.XmlPullParserException;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.Proxy;
import java.net.URL;
import java.util.ArrayList;
import java.util.List;
import java.util.Set;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.ExecutorCompletionService;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.SecureRandom;
import java.security.Signature;
import java.security.cert.CertificateFactory;
import java.security.cert.X509Certificate;
import java.security.spec.MGF1ParameterSpec;
import java.util.Arrays;
import java.util.Date;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.Semaphore;
import java.util.concurrent.atomic.AtomicReference;
import java.util.concurrent.locks.ReentrantLock;
import java.util.function.BooleanSupplier;
import javax.crypto.Cipher;
import javax.crypto.spec.OAEPParameterSpec;
import javax.crypto.spec.PSource;

public final class DirectInviteTunnel {
    public static final class PublicDirectDisabled extends IOException {
        PublicDirectDisabled() { super("Host reported public direct access disabled"); }
    }

    public static final class TunnelHostUnreachable extends IOException {
        TunnelHostUnreachable() { super("Host discovery failed through the direct tunnel"); }
    }

    public static final class PunchUnsuccessful extends IOException {
        public final boolean publicEntryReportedEnabled;
        PunchUnsuccessful(boolean publicEntryReportedEnabled, Exception cause) {
            super("P2P transport could not establish a direct path", cause);
            this.publicEntryReportedEnabled = publicEntryReportedEnabled;
        }
    }

    private enum Route {
        SYSTEM(R.string.route_system_vpn), NO_NETWORK(R.string.invite_vpn_no_network),
        DIRECT_FAILED(R.string.invite_vpn_punch_failed), BOUND(R.string.route_bound_media);
        final int label;
        Route(int label) { this.label = label; }
    }

    static final class Path {
        private final Session session;
        private final String hostId;
        final AddressTuple address;
        final Network defaultNetwork, boundNetwork;
        final boolean preferPhysical;
        private final Route route;
        private final String key;
        private final HostInvite invitation;
        private final X509Certificate peerCertificate;
        private final long establishedMs = SystemClock.elapsedRealtime();

        boolean retryForExplicitInvite(Context context) {
            if ((route != Route.NO_NETWORK && route != Route.DIRECT_FAILED) ||
                    SystemClock.elapsedRealtime() - establishedMs < 30000) return false;
            return NetHelper.allowedInviteNetwork(context) != null;
        }

        private Path(Session session, String hostId, AddressTuple address, Network defaultNetwork, Network boundNetwork,
                     boolean preferPhysical, Route route, String key, HostInvite invitation, X509Certificate peerCertificate) {
            this.session = session;
            this.hostId = hostId;
            this.address = address;
            this.defaultNetwork = defaultNetwork;
            this.boundNetwork = boundNetwork;
            this.preferPhysical = preferPhysical;
            this.route = route;
            this.key = key;
            this.invitation = invitation;
            this.peerCertificate = peerCertificate;
        }

        boolean current(Context ctx) {
            ConnectivityManager cm = NetHelper.connectivity(ctx);
            Network visibleDefault = NetHelper.activeNetwork(cm);
            // Android can withhold active-network information in the background.
            // Reuse a healthy tunnel unless a different bearer is actually observed.
            return session.alive() && preferPhysical == NetHelper.preferPhysicalInviteNetwork(ctx)
                    && (visibleDefault == null || java.util.Objects.equals(defaultNetwork, visibleDefault))
                    && (boundNetwork == null || visibleDefault == null
                            || (cm != null && cm.getNetworkCapabilities(boundNetwork) != null));
        }
    }

    private static final ConcurrentHashMap<String, Path> sessions = new ConcurrentHashMap<>();
    private static final ConcurrentHashMap<String, Path> preferredPaths = new ConcurrentHashMap<>();
    private static final ConcurrentHashMap<String, RetainedPath> retained = new ConcurrentHashMap<>();
    private static final long KEEPALIVE_PROBE_INTERVAL_MS = 10_000;
    private static final long RECONNECT_BACKOFF_MS = 60_000;

    private static final class RetainedPath {
        final String clientId;
        final Path path;
        volatile long verifiedAt;
        long retryAt;
        long probeAt;
        int failedProbes;
        NvHTTP probe;

        RetainedPath(Path path, String clientId) {
            this.path = path;
            this.clientId = clientId;
        }

        boolean keepAlive(Context context, long now) {
            if (now < probeAt) return failedProbes < 2;
            boolean verified = false;
            try {
                if (probe == null) {
                    probe = new NvHTTP(path.address, 0, clientId, path.peerCertificate,
                            PlatformBinding.getCryptoProvider(context));
                }
                ComputerDetails peer = probe.getPinnedLanComputerDetails();
                verified = path.hostId.equalsIgnoreCase(peer.uuid) && peer.pairState == PairingManager.PairState.PAIRED;
            } catch (IOException | XmlPullParserException unavailable) {
                // A transient lost probe can recover on the same QUIC connection.
            }
            if (verified) {
                if (probeAt == 0 || failedProbes > 0) LimeLog.info("PiuLink background P2P verified the retained tunnel");
                failedProbes = 0;
                verifiedAt = SystemClock.elapsedRealtime();
            } else if (++failedProbes == 1) {
                // Keep the transport for a transient miss, but clear its
                // freshness immediately so foreground polling probes again.
                verifiedAt = 0;
                LimeLog.warning("PiuLink background P2P probe missed on the retained tunnel");
            } else {
                verifiedAt = 0;
            }
            probeAt = now + KEEPALIVE_PROBE_INTERVAL_MS;
            return failedProbes < 2;
        }
    }

    private static final Semaphore sessionSlots = new Semaphore(4);
    private static final ReentrantLock[] connectionLocks = new ReentrantLock[64];

    static {
        for (int index = 0; index < connectionLocks.length; index++) {
            connectionLocks[index] = new ReentrantLock();
        }
    }

    private static ReentrantLock connectionLock(String uuid) {
        int hash = uuid.toLowerCase(java.util.Locale.ROOT).hashCode();
        return connectionLocks[Math.floorMod(hash, connectionLocks.length)];
    }

    public static boolean recoveryNetworkReady(Context context) {
        ConnectivityManager manager = NetHelper.connectivity(context);
        if (manager == null) return false;
        Network active = NetHelper.activeNetwork(manager);
        if (active == null) return false;
        NetworkCapabilities capabilities = manager.getNetworkCapabilities(active);
        if (capabilities == null) return false;
        if (!capabilities.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) return true;

        // A VPN can remain the default while Wi-Fi or cellular reconnects underneath it.
        for (Network network : manager.getAllNetworks()) {
            NetworkCapabilities underlying = manager.getNetworkCapabilities(network);
            if (underlying != null && underlying.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
                    && underlying.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)) return true;
        }
        return false;
    }

    public static final class Recovery {
        private final String inviteKey;
        private final Path failedPath;

        private Recovery(String inviteKey, Path failedPath) {
            this.inviteKey = inviteKey;
            this.failedPath = failedPath;
        }

        public void reconnect(Context context, X509Certificate pinned) throws IOException, InterruptedException {
            String link = ConnectionHistory.lastAcceptedInvite(context, failedPath.hostId);
            if (pinned == null || HostInvite.parseUri(link) == null) {
                throw new IOException("No paired invitation available for stream recovery");
            }
            HostInvite invite = HostInvite.parse(link);
            if (!inviteKey.equals(pathKey(invite))) {
                throw new IOException("The invitation changed during the stream");
            }
            connect(context, invite, pinned, failedPath);
        }
    }

    public static Recovery captureRecovery(String address, String hostId) {
        if (address == null || !address.startsWith("127.") || hostId == null) return null;
        for (java.util.Map.Entry<String, Path> entry : sessions.entrySet()) {
            Path path = entry.getValue();
            if (address.equals(path.address.address) && hostId.equalsIgnoreCase(path.hostId)) {
                return new Recovery(entry.getKey(), path);
            }
        }
        return null;
    }

    public static AddressTuple preferred(Context ctx, String uuid) {
        Path path = uuid == null ? null : preferredPaths.get(uuid.toLowerCase(java.util.Locale.ROOT));
        return path != null && path.current(ctx) ? path.address : null;
    }
    static Path active(Context ctx, HostInvite invite) {
        Path path = sessions.get(pathKey(invite));
        if (path != null && path.current(ctx)) return path;
        if (invite.uuid != null) {
            Path preferred = preferredPaths.get(invite.uuid.toLowerCase(java.util.Locale.ROOT));
            if (preferred != null && preferred.current(ctx) && preferred.invitation != null
                    && invite.room.equals(preferred.invitation.room)) {
                return preferred;
            }
        }
        return null;
    }
    private static String pathKey(HostInvite invite) {
        return invite.serviceBase + "#" + invite.room + "." + invite.uuid;
    }
    static boolean isCurrentEndpoint(Context context, AddressTuple address) {
        if (address == null || !address.address.startsWith("127.")) return false;
        for (Path path : sessions.values()) {
            if (address.equals(path.address) && path.current(context)) return true;
        }
        return false;
    }

    public static boolean isEndpoint(String address) {
        if (address == null || !address.startsWith("127.")) return false;
        for (Path path : sessions.values()) if (address.equals(path.address.address) && path.session.alive()) return true;
        return false;
    }
    /** Return the private listener for this paired host, never the phone's receiver port. */
    public static int fileTransferPort(String address, String hostId) {
        if (address == null || hostId == null) return 0;
        for (Path path : sessions.values()) {
            if (address.equals(path.address.address) && path.hostId.equalsIgnoreCase(hostId) && path.session.alive()) {
                return (int) path.session.fileTransferLocalPort();
            }
        }
        return 0;
    }
    public static int routeLabel(String address) {
        for (Path path : sessions.values())
            if (path.address.address.equals(address) && path.session.alive()) return path.route.label;
        return R.string.route_system_vpn;
    }

    public static Network boundNetwork(String address) {
        for (Path path : sessions.values())
            if (path.address.address.equals(address) && path.session.alive()) return path.boundNetwork;
        return null;
    }
    private static final SecureRandom random = new SecureRandom();

    private static final class SignalingResult {
        final String serviceBase;
        final JSONObject body;
        SignalingResult(String serviceBase, JSONObject body) {
            this.serviceBase = serviceBase;
            this.body = body;
        }
    }

    private static final class ServerClockAnchor {
        final long serverUnixSec;
        final long capturedElapsedMs;
        ServerClockAnchor(long serverUnixSec, long capturedElapsedMs) {
            this.serverUnixSec = serverUnixSec;
            this.capturedElapsedMs = capturedElapsedMs;
        }
        long currentUnixSec() {
            long elapsedSec = Math.max(0L, (SystemClock.elapsedRealtime() - capturedElapsedMs) / 1000L);
            return serverUnixSec + elapsedSec;
        }
    }

    private static final class OfferClockSkew extends IOException {
        OfferClockSkew() { super("P2P open HTTP 400 (clock skew)"); }
    }

    private static final AtomicReference<ServerClockAnchor> lastServerClock = new AtomicReference<>();

    private static long anchoredOfferTimeSec() {
        ServerClockAnchor anchor = lastServerClock.get();
        return anchor != null ? anchor.currentUnixSec() : (System.currentTimeMillis() / 1000L);
    }

    private static SignalingResult postConcurrent(Context ctx, String route, HostInvite invite, JSONObject body,
                                                  Network boundNetwork)
            throws IOException, JSONException, InterruptedException {
        List<String> servers = invite.candidateServers(HostInvite.getConfiguredServers(ctx));
        if (servers.size() == 1) {
            String server = servers.get(0);
            return new SignalingResult(server, postSingleServer(server, route, invite, body, boundNetwork));
        }
        ExecutorService pool = Executors.newFixedThreadPool(servers.size(), runnable -> {
            Thread thread = new Thread(runnable, "PiuLink-P2pRace-" + route);
            thread.setDaemon(true);
            return thread;
        });
        ExecutorCompletionService<SignalingResult> ecs = new ExecutorCompletionService<>(pool);
        List<Future<SignalingResult>> futures = new ArrayList<>(servers.size());
        for (String server : servers) {
            futures.add(ecs.submit(() -> {
                JSONObject reply = postSingleServer(server, route, invite, body, boundNetwork);
                return new SignalingResult(server, reply);
            }));
        }
        PublicDirectDisabled disabledFailure = null;
        FileNotFoundException offlineFailure = null;
        IOException transientFailure = null;
        IOException nonTlsFailure = null;
        Throwable firstFailure = null;
        try {
            for (int i = 0; i < servers.size(); i++) {
                Future<SignalingResult> done = ecs.take();
                try {
                    SignalingResult winner = done.get();
                    if (winner != null && winner.body != null) {
                        LimeLog.info("PiuLink P2P v2/" + route + " won by " + winner.serviceBase);
                        return winner;
                    }
                } catch (ExecutionException failed) {
                    Throwable cause = failed.getCause();
                    if (firstFailure == null) firstFailure = cause;
                    if (cause instanceof PublicDirectDisabled) {
                        disabledFailure = (PublicDirectDisabled) cause;
                    } else if (cause instanceof FileNotFoundException && offlineFailure == null) {
                        offlineFailure = (FileNotFoundException) cause;
                    } else if (cause instanceof IOException && transientFailure == null
                            && HostInvite.isTransient((IOException) cause)) {
                        transientFailure = (IOException) cause;
                    } else if (cause instanceof IOException && nonTlsFailure == null
                            && !HostInvite.isTlsFailure(cause)) {
                        nonTlsFailure = (IOException) cause;
                    }
                }
            }
            if (disabledFailure != null) throw disabledFailure;
            if (offlineFailure != null) throw offlineFailure;
            if (transientFailure != null) throw transientFailure;
            if (nonTlsFailure != null) throw nonTlsFailure;
            if (firstFailure instanceof IOException) throw (IOException) firstFailure;
            if (firstFailure instanceof JSONException) throw (JSONException) firstFailure;
            if (firstFailure instanceof InterruptedException) throw (InterruptedException) firstFailure;
            throw new IOException("P2P " + route + " unavailable across all rendezvous servers", firstFailure);
        } finally {
            for (Future<SignalingResult> future : futures) {
                future.cancel(true);
            }
            pool.shutdownNow();
        }
    }

    private static SignalingResult postOpenSequential(Context ctx, HostInvite invite, JSONObject offer,
                                                      String preferredServer, Network boundNetwork)
            throws IOException, JSONException, InterruptedException {
        List<String> servers = invite.candidateServers(HostInvite.getConfiguredServers(ctx));
        if (servers.size() == 1) {
            String server = servers.get(0);
            return new SignalingResult(server, postSingleServer(server, "open", invite, offer, boundNetwork));
        }
        String winner = preferredServer;
        if (winner == null || !servers.contains(winner)) {
            // Race read-only v2/identity concurrently to pick the fastest reachable server
            // without sending the same offer.id to multiple servers concurrently.
            SignalingResult identityWinner = postConcurrent(ctx, "identity", invite, null, boundNetwork);
            winner = identityWinner.serviceBase;
        }
        List<String> ordered = new ArrayList<>(servers.size());
        if (winner != null) {
            ordered.add(winner);
        }
        for (String server : servers) {
            if (!ordered.contains(server)) {
                ordered.add(server);
            }
        }
        PublicDirectDisabled disabledFailure = null;
        FileNotFoundException offlineFailure = null;
        IOException transientFailure = null;
        IOException nonTlsFailure = null;
        Throwable firstFailure = null;
        for (String server : ordered) {
            if (Thread.currentThread().isInterrupted()) throw new InterruptedException();
            try {
                JSONObject reply = postSingleServer(server, "open", invite, offer, boundNetwork);
                LimeLog.info("PiuLink P2P v2/open succeeded on " + server);
                return new SignalingResult(server, reply);
            } catch (OfferClockSkew skew) {
                throw skew;
            } catch (PublicDirectDisabled disabled) {
                if (firstFailure == null) firstFailure = disabled;
                disabledFailure = disabled;
            } catch (FileNotFoundException offline) {
                if (firstFailure == null) firstFailure = offline;
                if (offlineFailure == null) offlineFailure = offline;
                LimeLog.warning("PiuLink P2P v2/open offline on " + server + "; trying next candidate");
            } catch (IOException failure) {
                if (firstFailure == null) firstFailure = failure;
                if (transientFailure == null && HostInvite.isTransient(failure)) {
                    transientFailure = failure;
                } else if (nonTlsFailure == null && !HostInvite.isTlsFailure(failure)) {
                    nonTlsFailure = failure;
                }
                LimeLog.warning("PiuLink P2P v2/open failed on " + server + " (" + failure.getMessage() + "); trying next candidate");
            } catch (JSONException failure) {
                if (firstFailure == null) firstFailure = failure;
                LimeLog.warning("PiuLink P2P v2/open invalid reply on " + server + " (" + failure.getMessage() + "); trying next candidate");
            }
        }
        if (disabledFailure != null) throw disabledFailure;
        if (offlineFailure != null) throw offlineFailure;
        if (transientFailure != null) throw transientFailure;
        if (nonTlsFailure != null) throw nonTlsFailure;
        if (firstFailure instanceof IOException) throw (IOException) firstFailure;
        if (firstFailure instanceof JSONException) throw (JSONException) firstFailure;
        throw new IOException("P2P open unavailable across all rendezvous servers", firstFailure);
    }

    private static final class SignalingReq {
        final String url;
        final String auth;
        final String body;
        SignalingReq(String url, String auth, String body) {
            this.url = url;
            this.auth = auth;
            this.body = body;
        }
    }

    private static JSONObject postSingleServer(String serverBase, String route, HostInvite invite, JSONObject body,
                                               Network boundNetwork)
            throws IOException, JSONException, InterruptedException {
        for (int attempt = 1; ; attempt++) {
            if (Thread.currentThread().isInterrupted()) throw new InterruptedException();
            SignalingReq request = signalingRequest(serverBase, route, invite, body);
            try {
                JSONObject reply = postOnce(route, request, 7000, boundNetwork);
                if ("open".equals(route) && reply.optString("ticket").isEmpty()) {
                    throw new IOException("P2P open reply missing ticket");
                }
                if ("identity".equals(route) && reply.optString("cert").isEmpty()) {
                    throw new IOException("P2P identity reply missing cert");
                }
                return reply;
            } catch (FileNotFoundException offline) {
                // The directory can publish a new room just before its host registers
                // with v2. Only retry while the original room and host UUID still resolve.
                if (attempt == 3 || invite.hostKey == null) throw offline;
                invite.resolveFromServer(serverBase, NvHTTP.DEFAULT_HTTP_PORT, boundNetwork);
                Thread.sleep(750L * attempt);
            } catch (OfferClockSkew skew) {
                throw skew;
            } catch (IOException failure) {
                if (Thread.currentThread().isInterrupted()) throw new InterruptedException();
                if (!HostInvite.isTransient(failure)) throw failure;
                if (attempt == 3) throw new IOException("P2P " + route + " unavailable after 3 attempts", failure);
                LimeLog.info("PiuLink P2P retrying " + route + " on " + serverBase + " after a network interruption");
                Thread.sleep(750L * attempt);
            }
        }
    }

    private static SignalingReq signalingRequest(String serviceBase, String route, HostInvite invite, JSONObject body) {
        return new SignalingReq(
                serviceBase + "v2/" + route,
                "Bearer " + invite.room,
                body == null ? "" : body.toString());
    }

    private static ServerClockAnchor recordServerDateHeader(String rawDate) {
        if (rawDate == null || rawDate.trim().isEmpty()) return null;
        try {
            java.text.SimpleDateFormat fmt = new java.text.SimpleDateFormat(
                    "EEE, dd MMM yyyy HH:mm:ss zzz", java.util.Locale.US);
            Date serverDate = fmt.parse(rawDate.trim());
            if (serverDate == null) return null;
            long unixSec = serverDate.getTime() / 1000L;
            if (unixSec <= 0L) return null;
            ServerClockAnchor anchor = new ServerClockAnchor(unixSec, SystemClock.elapsedRealtime());
            lastServerClock.set(anchor);
            return anchor;
        } catch (Exception ignored) {
            LimeLog.warning("DirectInviteTunnel.parseServerClock ignored " + ignored.getClass().getSimpleName());
            return null;
        }
    }

    private static JSONObject postOnce(String route, SignalingReq request, int timeoutMs, Network boundNetwork)
            throws IOException, JSONException {
        if (boundNetwork != null) {
            return postOnceBound(route, request, timeoutMs, boundNetwork);
        }
        JSONObject rpc = new JSONObject();
        rpc.put("url", request.url);
        rpc.put("method", "POST");
        rpc.put("contentType", "application/json");
        if (request.auth != null && !request.auth.isEmpty()) {
            rpc.put("authorization", request.auth);
        }
        rpc.put("body", request.body);
        rpc.put("timeoutMs", timeoutMs);
        rpc.put("followRedirects", false);
        String raw = com.limelight.piulink.PiuLinkRustBridge.invoke("publicHttpsRequest", rpc.toString());
        JSONObject resp = new JSONObject(raw);
        if (!resp.optBoolean("ok", false)) {
            throw new IOException(resp.optString("error", "P2P Rust signaling failed"));
        }
        JSONObject data = resp.optJSONObject("data");
        String dateHeader = data != null ? data.optString("dateHeader", "") : "";
        int status = data != null ? data.optInt("status", 0) : 0;
        String bodyStr = data != null ? data.optString("body", "") : "";
        return parseSignalingResponse(route, status, bodyStr, dateHeader);
    }

    /**
     * Executes v2/identity or v2/open directly over the selected physical Android Network
     * (via Network.openConnection) so signaling and UDP hole-punching stay on the same
     * physical bearer when bypassing an active VPN.
     */
    private static JSONObject postOnceBound(String route, SignalingReq request, int timeoutMs, Network boundNetwork)
            throws IOException, JSONException {
        HttpURLConnection connection = (HttpURLConnection) boundNetwork.openConnection(new URL(request.url), Proxy.NO_PROXY);
        try {
            connection.setInstanceFollowRedirects(false);
            connection.setUseCaches(false);
            connection.setConnectTimeout(timeoutMs);
            connection.setReadTimeout(timeoutMs);
            connection.setRequestMethod("POST");
            connection.setRequestProperty("Content-Type", "application/json");
            connection.setRequestProperty("User-Agent", "PiuLink-Android-Bound");
            if (request.auth != null && !request.auth.isEmpty()) {
                connection.setRequestProperty("Authorization", request.auth);
            }
            byte[] payload = request.body == null ? new byte[0] : request.body.getBytes(StandardCharsets.UTF_8);
            connection.setFixedLengthStreamingMode(payload.length);
            connection.setDoOutput(true);
            try (OutputStream out = connection.getOutputStream()) {
                if (payload.length > 0) {
                    out.write(payload);
                }
            }
            int status = connection.getResponseCode();
            String dateHeader = connection.getHeaderField("Date");
            InputStream stream = status >= 400 ? connection.getErrorStream() : connection.getInputStream();
            String bodyStr = "";
            if (stream != null) {
                ByteArrayOutputStream buffer = new ByteArrayOutputStream();
                try (InputStream input = stream) {
                    byte[] chunk = new byte[1024];
                    int read;
                    while ((read = input.read(chunk)) != -1) {
                        if (buffer.size() + read > 65536) {
                            throw new IOException("P2P " + route + " reply too large");
                        }
                        buffer.write(chunk, 0, read);
                    }
                }
                bodyStr = buffer.toString(StandardCharsets.UTF_8.name());
            }
            return parseSignalingResponse(route, status, bodyStr, dateHeader);
        } finally {
            connection.disconnect();
        }
    }

    private static JSONObject parseSignalingResponse(String route, int status, String bodyStr, String dateHeader)
            throws IOException, JSONException {
        ServerClockAnchor anchor = recordServerDateHeader(dateHeader);
        if (status == 404) throw new FileNotFoundException("P2P host offline");
        if (status == 403 && "open".equals(route)) throw new PublicDirectDisabled();
        if (status == 400 && "open".equals(route)) {
            String detail = bodyStr.trim();
            if (detail.length() > 512) detail = detail.substring(0, 512);
            String lowerDetail = detail.toLowerCase(java.util.Locale.ROOT);
            boolean bodyIndicatesSkew = lowerDetail.contains("clock")
                    || lowerDetail.contains("skew")
                    || lowerDetail.contains("timestamp")
                    || lowerDetail.contains("time")
                    || lowerDetail.contains("expired");
            boolean localClockDrifted = detail.isEmpty() && anchor != null
                    && Math.abs((System.currentTimeMillis() / 1000L) - anchor.serverUnixSec) > 30L;
            if (anchor != null && (bodyIndicatesSkew || localClockDrifted)) {
                throw new OfferClockSkew();
            }
            throw new IOException(detail.isEmpty()
                    ? "P2P " + route + " HTTP 400"
                    : "P2P " + route + " HTTP 400: " + detail);
        }
        if (status >= 502 && status <= 504) throw new HostInvite.ServiceUnavailable(status);
        if (status != 200) throw new IOException("P2P " + route + " HTTP " + status);
        if (bodyStr.isEmpty()) throw new IOException("P2P " + route + " returned an empty reply");
        return new JSONObject(bodyStr);
    }

    private static String encode(byte[] bytes) { return Base64.encodeToString(bytes, Base64.NO_WRAP); }

    static Path connect(Context ctx, HostInvite invite, X509Certificate pinned, Path failedProbe)
            throws IOException, InterruptedException {
        return connect(ctx, invite, pinned, failedProbe, null);
    }

    static Path connect(Context ctx, HostInvite invite, X509Certificate pinned, Path failedProbe,
                                     java.util.function.IntConsumer progress)
            throws IOException, InterruptedException {
        return connect(ctx, invite, pinned, failedProbe, progress, null);
    }

    static Path reconnectInBackground(Context ctx, HostInvite invite, X509Certificate pinned, Path failedProbe,
                                      BooleanSupplier mayReconnect) throws IOException, InterruptedException {
        return connect(ctx, invite, pinned, failedProbe, null, mayReconnect);
    }

    private static Path connect(Context ctx, HostInvite invite, X509Certificate pinned, Path failedProbe,
                                java.util.function.IntConsumer progress, BooleanSupplier mayReconnect)
            throws IOException, InterruptedException {
        byte[] key = new byte[32];
        ReentrantLock lock = connectionLock(invite.uuid);
        lock.lockInterruptibly();
        boolean reserved = false;
        try {
            // A background worker may have waited for a foreground connection to release this lock.
            if (mayReconnect != null && !mayReconnect.getAsBoolean()) return null;
            long start = SystemClock.elapsedRealtime();
            String inviteKey = pathKey(invite);
            byte[] tag = MessageDigest.getInstance("SHA-256").digest(inviteKey.getBytes(StandardCharsets.US_ASCII));
            String listener = "127." + (1 + (tag[0] & 0xff) % 254) + "." + (tag[1] & 0xff) + "." + (1 + (tag[2] & 0xff) % 254);
            String normalizedHostId = invite.uuid.toLowerCase(java.util.Locale.ROOT);
            Path existing = sessions.get(inviteKey);
            if (existing != null) {
                // A second caller may already have replaced the exact path we probed.
                if (existing != failedProbe && existing.current(ctx) && !existing.retryForExplicitInvite(ctx)) return existing;
                if (mayReconnect != null && !mayReconnect.getAsBoolean()) return null;
                stopPath(inviteKey, existing);
                LimeLog.info("PiuLink P2P reconnecting to upgrade or recover the previous tunnel");
            }
            sessions.forEach((id, path) -> {
                if (!path.session.alive() || normalizedHostId.equals(path.hostId)) stopPath(id, path);
            });
            reserved = sessionSlots.tryAcquire();
            if (!reserved) throw new IOException("Too many active P2P hosts");
            LimeLog.info("PiuLink P2P starting at " + start);
            ConnectivityManager cm = NetHelper.connectivity(ctx);
            Network defaultNetwork = NetHelper.activeNetwork(cm);
            boolean preferPhysical = NetHelper.preferPhysicalInviteNetwork(ctx);
            Network network = NetHelper.allowedInviteNetwork(ctx);
            LinkProperties link = cm == null || network == null ? null : cm.getLinkProperties(network);
            if (network != null && (link == null || link.getInterfaceName() == null)) {
                network = null;
                link = null;
            }
            // Only the holder of this exact Host key can decrypt and authenticate
            // the session. A paired device already has the trusted certificate.
            X509Certificate cert = pinned;
            String publicDirect = "";
            String preferredServer = null;
            if (cert == null) {
                if (progress != null) progress.accept(com.limelight.R.string.connection_verify_invite_identity);
                SignalingResult identityResult;
                try {
                    identityResult = postConcurrent(ctx, "identity", invite, null, network);
                } catch (IOException boundFailure) {
                    if (network != null && NetHelper.isNetworkBindingDenied(boundFailure)) {
                        NetHelper.noteDirectNetworkBindingDenied(network);
                        network = null;
                        link = null;
                        identityResult = postConcurrent(ctx, "identity", invite, null, null);
                    } else {
                        throw boundFailure;
                    }
                }
                preferredServer = identityResult.serviceBase;
                JSONObject identity = identityResult.body;
                publicDirect = identity.optString("publicDirect");
                byte[] peer = Base64.decode(identity.getString("cert"), Base64.DEFAULT);
                cert = (X509Certificate)CertificateFactory.getInstance("X.509")
                        .generateCertificate(new ByteArrayInputStream(peer));
            }

            if (invite.hostKey != null) {
                byte[] hash = java.security.MessageDigest.getInstance("SHA-256").digest(cert.getPublicKey().getEncoded());
                StringBuilder fingerprint = new StringBuilder(64);
                for (byte value : hash) fingerprint.append(String.format(java.util.Locale.ROOT, "%02X", value & 255));
                if (!invite.hostKey.contentEquals(fingerprint)) throw new IOException("PiuLink Host identity mismatch");
                if ("disabled".equals(publicDirect)) throw new PublicDirectDisabled();
            }

            if (progress != null) progress.accept(com.limelight.R.string.connection_register_punch);
            String config;
            try {
                config = openConfiguration(ctx, invite, cert, key, listener, preferredServer, link, network);
            } catch (IOException boundFailure) {
                if (network != null && NetHelper.isNetworkBindingDenied(boundFailure)) {
                    NetHelper.noteDirectNetworkBindingDenied(network);
                    network = null;
                    link = null;
                    LinkProperties defaultLink = cm == null || defaultNetwork == null ? null : cm.getLinkProperties(defaultNetwork);
                    config = openConfiguration(ctx, invite, cert, key, listener, preferredServer, defaultLink, null);
                } else {
                    throw boundFailure;
                }
            }
            if (progress != null) progress.accept(com.limelight.R.string.connection_probe_punch);
            Route route = preferPhysical && NetHelper.isActiveNetworkVpn(ctx) ? Route.NO_NETWORK : Route.SYSTEM;
            Session session;
            if (network != null && link != null && link.getInterfaceName() != null) {
                final Network physical = network;
                try {
                    session = NativeTunnel.startOnNetwork(config, link.getInterfaceName(), physical.getNetworkHandle());
                    route = Route.BOUND;
                } catch (Exception unavailable) {
                    if (Thread.currentThread().isInterrupted()) throw new InterruptedException();
                    if (unavailable instanceof java.io.FileNotFoundException) throw unavailable;
                    if (isFatalPunchFailure(unavailable)) {
                        publicDirect = confirmPublicDirectStatus(ctx, invite, cert, publicDirect, physical);
                        if ("disabled".equals(publicDirect)) throw new PublicDirectDisabled();
                        throw new PunchUnsuccessful("enabled".equals(publicDirect), unavailable);
                    }
                    LimeLog.info("PiuLink direct bearer unavailable (" + unavailable.getMessage() + "); retrying the system route");
                    network = null;
                    LinkProperties defaultLink = cm == null || defaultNetwork == null ? null : cm.getLinkProperties(defaultNetwork);
                    session = startTransport(ctx, openConfiguration(ctx, invite, cert, key, listener, null, defaultLink, null), invite, cert, publicDirect);
                    route = NetHelper.isActiveNetworkVpn(ctx) ? Route.DIRECT_FAILED : Route.SYSTEM;
                }
            } else {
                network = null;
                session = startTransport(ctx, config, invite, cert, publicDirect);
            }
            if (Thread.currentThread().isInterrupted()) { session.stop(); throw new InterruptedException(); }
            AddressTuple address;
            try {
                address = boundEndpoint(new JSONObject(session.statsJSON()), listener);
            } catch (Exception invalidEndpoint) {
                session.stop();
                throw new IOException("Invalid local P2P endpoint", invalidEndpoint);
            }
            Path path = new Path(session, normalizedHostId, address, defaultNetwork, network, preferPhysical, route,
                    inviteKey, invite, cert);
            sessions.put(inviteKey, path);
            preferredPaths.put(normalizedHostId, path);
            reserved = false; // The registered path now owns the slot.
            monitor(inviteKey, path);
            LimeLog.info("PiuLink P2P media route " + route.name());
            LimeLog.info("PiuLink P2P ready in " + (SystemClock.elapsedRealtime()-start) + " ms, selected peer " + session.peerAddress());
            return path;
        } catch (InterruptedException cancelled) { throw cancelled; }
        catch (Exception failure) {
            LimeLog.warning("PiuLink P2P failed: " + failure.getMessage());
            if (failure instanceof IOException) throw (IOException)failure;
            throw new IOException("Could not establish a direct P2P session", failure);
        } finally {
            if (reserved) sessionSlots.release();
            Arrays.fill(key, (byte) 0);
            lock.unlock();
        }
    }

    static AddressTuple boundEndpoint(JSONObject stats, String requestedHost) throws IOException {
        // Older cores did not return the selected listener. Current Android
        // sessions preserve the standard media ports on an alternate loopback.
        String host = stats.optString("listenHost", requestedHost);
        int port = stats.optInt("httpPort", NvHTTP.DEFAULT_HTTP_PORT);
        if (!host.startsWith("127.") || !android.util.Patterns.IP_ADDRESS.matcher(host).matches()
                || port < 1 || port > 65535) {
            throw new IOException("Invalid loopback listener");
        }
        return new AddressTuple(host, port);
    }

    private static boolean isFatalPunchFailure(Exception failure) {
        String message = failure.getMessage();
        if (message == null) return false;
        String lower = message.toLowerCase(java.util.Locale.ROOT);
        return lower.contains("authentication failed")
                || lower.contains("ice signaling http 4")
                || lower.contains("lease has expired")
                || lower.contains("disabled");
    }

    private static String confirmPublicDirectStatus(Context ctx, HostInvite invite, X509Certificate cert,
                                                    String current, Network boundNetwork) {
        if (invite.hostKey == null) return current;
        for (String serverBase : invite.candidateServers(HostInvite.getConfiguredServers(ctx))) {
            try {
                JSONObject reply = postOnce("identity", signalingRequest(serverBase, "identity", invite, null), 2000, boundNetwork);
                if (MessageDigest.isEqual(cert.getEncoded(), Base64.decode(reply.getString("cert"), Base64.DEFAULT))) {
                    return reply.optString("publicDirect");
                }
            } catch (Exception failure) {
                // Older or unavailable signaling cannot confirm the current Host setting.
                com.limelight.LimeLog.warning("DirectInviteTunnel confirmPublicDirectStatus (" + serverBase + ") failed: " + failure.getMessage());
            }
        }
        return current;
    }

    private static Session startTransport(Context ctx, String config, HostInvite invite, X509Certificate cert, String publicDirect)
            throws IOException, InterruptedException {
        try {
            return NativeTunnel.start(config);
        } catch (Exception failure) {
            if (Thread.currentThread().isInterrupted() || failure instanceof InterruptedException) throw new InterruptedException();
            publicDirect = confirmPublicDirectStatus(ctx, invite, cert, publicDirect, null);
            if ("disabled".equals(publicDirect)) throw new PublicDirectDisabled();
            if (Thread.currentThread().isInterrupted()) throw new InterruptedException();
            throw new PunchUnsuccessful("enabled".equals(publicDirect), failure);
        }
    }

    private static String extractDefaultGatewayV4(LinkProperties link) {
        if (link == null) return null;
        try {
            for (android.net.RouteInfo route : link.getRoutes()) {
                if (route == null || !route.isDefaultRoute()) continue;
                java.net.InetAddress gw = route.getGateway();
                if (gw instanceof java.net.Inet4Address && !gw.isAnyLocalAddress() && !gw.isLoopbackAddress()) {
                    return gw.getHostAddress();
                }
            }
        } catch (Throwable ignored) {
            return null;
        }
        return null;
    }

    private static String openConfiguration(Context ctx, HostInvite invite, X509Certificate cert, byte[] key,
                                            String listener, String preferredServer, LinkProperties link,
                                            Network boundNetwork) throws Exception {
        random.nextBytes(key);
        Cipher cipher = Cipher.getInstance("RSA/ECB/OAEPPadding");
        cipher.init(Cipher.ENCRYPT_MODE, cert.getPublicKey(),
                new OAEPParameterSpec("SHA-256","MGF1",MGF1ParameterSpec.SHA256,PSource.PSpecified.DEFAULT));
        String wrapped = encode(cipher.doFinal(key));
        LimelightCryptoProvider local = PlatformBinding.getCryptoProvider(ctx);
        String id = null;
        SignalingResult openReply = null;
        for (int clockAttempt = 0; clockAttempt < 2; clockAttempt++) {
            id = UUID.randomUUID().toString().replace("-", "");
            long time = anchoredOfferTimeSec();
            Signature signature = Signature.getInstance("SHA256withRSA");
            signature.initSign(local.getClientPrivateKey());
            signature.update(("piulink-punch-v2\n" + invite.room + "\n" + id + "\n" + time + "\n" + wrapped)
                    .getBytes(StandardCharsets.US_ASCII));
            JSONObject offer = new JSONObject().put("id", id).put("time", time)
                    .put("cert", encode(local.getClientCertificate().getEncoded()))
                    .put("wrapped", wrapped).put("signature", encode(signature.sign()));
            try {
                openReply = postOpenSequential(ctx, invite, offer, preferredServer, boundNetwork);
                break;
            } catch (OfferClockSkew skew) {
                if (clockAttempt > 0) throw new IOException("P2P open HTTP 400", skew);
                LimeLog.info("PiuLink P2P open rejected with HTTP 400; retrying once with server Date clock anchor");
            }
        }
        String ticket = openReply.body.getString("ticket");
        JSONObject lease = new JSONObject().put("serviceBase", openReply.serviceBase).put("leaseId", id).put("ticket", ticket)
                .put("transportKey", Base64.encodeToString(key, Base64.URL_SAFE | Base64.NO_PADDING | Base64.NO_WRAP))
                .put("sourceClientId", "source").put("hostClientId", "host");
        if (Thread.currentThread().isInterrupted()) throw new InterruptedException();
        JSONObject cfg = new JSONObject().put("role", "source").put("clientId", "source")
                .put("reverseFileTransfer", true)
                .put("listenHost", listener).put("lease", lease);
        String gatewayV4 = extractDefaultGatewayV4(link);
        if (gatewayV4 != null) {
            cfg.put("defaultGatewayV4", gatewayV4);
        }
        return cfg.toString();
    }

    static void retainVerified(Context context, String hostId, AddressTuple address, String clientId) {
        if (hostId == null || address == null) return;
        Path path = preferredPaths.get(hostId.toLowerCase(java.util.Locale.ROOT));
        if (path == null || !path.address.equals(address) || !path.session.alive()) return;
        retained.compute(path.hostId, (id, entry) -> {
            if (preferredPaths.get(id) != path || !path.session.alive()) return entry;
            RetainedPath verified = entry != null && entry.path == path ? entry : new RetainedPath(path, clientId);
            verified.verifiedAt = SystemClock.elapsedRealtime();
            return verified;
        });
        P2pKeepAliveService.ensureRunning(context);
    }

    static long retainedVerificationTime(Context context, String hostId, AddressTuple address) {
        if (hostId == null || address == null) return 0;
        String id = hostId.toLowerCase(java.util.Locale.ROOT);
        RetainedPath entry = retained.get(id);
        return entry != null && entry.path == preferredPaths.get(id) &&
                entry.path.address.equals(address) && entry.path.current(context) ? entry.verifiedAt : 0;
    }

    static boolean hasRetainedPaths() { return !retained.isEmpty(); }

    static void pauseRetainedPaths(ConnectivityManager manager, P2pKeepAliveService.Bearer defaultBearer) {
        retained.values().forEach(entry -> {
            Path path = entry.path;
            P2pKeepAliveService.Bearer bearer = path.boundNetwork == null || manager == null ? defaultBearer
                    : P2pKeepAliveService.Bearer.classify(manager.getNetworkCapabilities(path.boundNetwork));
            if (bearer == P2pKeepAliveService.Bearer.NON_WIFI && stopPath(path.key, path)) {
                LimeLog.info("PiuLink paused a non-Wi-Fi P2P path at its background traffic limit");
            }
        });
    }

    static boolean maintainRetainedPaths(Context context, BooleanSupplier mayMaintain, BooleanSupplier mayReconnect) {
        for (RetainedPath entry : retained.values()) {
            if (!mayMaintain.getAsBoolean() || Thread.currentThread().isInterrupted()) return false;
            Path path = entry.path;
            if (path.invitation == null || path.peerCertificate == null || retained.get(path.hostId) != entry) continue;
            long now = SystemClock.elapsedRealtime();
            if (path.current(context) && !path.retryForExplicitInvite(context)) {
                Network preferred = path.boundNetwork == null ? null : NetHelper.allowedInviteNetwork(context);
                if ((preferred == null || preferred.equals(path.boundNetwork)) && entry.keepAlive(context, now)) continue;
            }
            if (now < entry.retryAt || !mayReconnect.getAsBoolean() || !recoveryNetworkReady(context)) continue;
            try {
                Path replacement = reconnectInBackground(context, path.invitation, path.peerCertificate, path,
                        () -> mayReconnect.getAsBoolean() && retained.get(path.hostId) == entry);
                if (replacement == null) return false;
                if (!retained.replace(path.hostId, entry, new RetainedPath(replacement, entry.clientId)) &&
                        retained.get(path.hostId) == null) {
                    stopPath(replacement.key, replacement);
                }
            } catch (InterruptedException cancelled) {
                Thread.currentThread().interrupt();
                return false;
            } catch (IOException failure) {
                entry.retryAt = SystemClock.elapsedRealtime() + RECONNECT_BACKOFF_MS;
                LimeLog.warning("PiuLink background P2P reconnect failed: " + failure.getClass().getSimpleName());
                return false;
            }
            // A later maintenance pass checks the traffic budget again before starting another attempt.
            return true;
        }
        return false;
    }

    static void disconnectRetainedPaths() {
        retained.forEach((hostId, entry) -> {
            if (retained.remove(hostId, entry)) {
                Path path = entry.path;
                stopPath(path.key, path);
            }
        });
    }

    static void close(String uuid) {
        if (uuid == null) return;
        String id = uuid.toLowerCase(java.util.Locale.ROOT);
        retained.remove(id);
        ReentrantLock lock = connectionLock(id);
        lock.lock();
        try {
            sessions.forEach((key, path) -> {
                if (id.equals(path.hostId)) stopPath(key, path);
            });
        } finally {
            lock.unlock();
        }
    }

    static void releaseUnverified(Path path) {
        if (path == null) return;
        ReentrantLock lock = connectionLock(path.hostId);
        lock.lock();
        try {
            RetainedPath entry = retained.get(path.hostId);
            if (entry != null && entry.path == path) return;
            if (stopPath(path.key, path)) {
                LimeLog.info("PiuLink P2P released unverified tunnel slot for host=" + path.hostId);
            }
        } finally {
            lock.unlock();
        }
    }

    private static boolean stopPath(String key, Path path) {
        if (sessions.remove(key, path)) {
            preferredPaths.remove(path.hostId, path);
            try {
                path.session.stop();
            } finally {
                sessionSlots.release();
            }
            return true;
        }
        return false;
    }

    private static void monitor(String id, Path path) {
        Session session = path.session;
        Thread worker = new Thread(() -> {
            long previousBytes = 0;
            try {
                while (session.alive()) {
                    Thread.sleep(10000);
                    JSONObject stats = new JSONObject(session.statsJSON());
                    long bytes = stats.optLong("UDPBytesSent") + stats.optLong("UDPBytesRecv");
                    if (bytes != previousBytes) {
                        previousBytes = bytes;
                        LimeLog.info("PiuLink P2P media bytes=" + bytes + " dropped=" + stats.optLong("DroppedDatagrams"));
                    }
                }
            } catch (InterruptedException e) { Thread.currentThread().interrupt(); }
            catch (JSONException failure) {
            com.limelight.LimeLog.warning("DirectInviteTunnel signaling JSON parse failed: " + failure.getMessage());
        }
            finally { stopPath(id, path); }
        }, "PiuLink P2P session");
        worker.setDaemon(true);
        worker.start();
    }
}
