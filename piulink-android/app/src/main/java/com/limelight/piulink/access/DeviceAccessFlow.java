package com.limelight.piulink.access;

import android.content.Context;
import android.net.Network;
import android.os.SystemClock;

import com.limelight.R;
import com.limelight.binding.PlatformBinding;
import com.limelight.utils.NetHelper;

import java.io.IOException;
import java.net.InetSocketAddress;
import java.net.InetAddress;
import java.net.InterfaceAddress;
import java.net.NetworkInterface;
import java.net.SocketException;
import java.net.Socket;
import java.util.Locale;
import java.util.concurrent.ConcurrentHashMap;

public final class DeviceAccessFlow {
    public static final int DEFAULT_PORT = 48011;
    public static final int MAX_PASSWORD_ATTEMPTS = 3;
    private static final ConcurrentHashMap<String, Integer> discoveredPorts = new ConcurrentHashMap<>();
    private static final String PREFS = "piulink_access_hosts";
    private static final ConcurrentHashMap<String, SavedPermit> permits = new ConcurrentHashMap<>();
    private static final ConcurrentHashMap<String, PendingPermit> pendingPermits = new ConcurrentHashMap<>();
    private static final ConcurrentHashMap<String, String> authRejections = new ConcurrentHashMap<>();

    public static boolean isReauthRequiredStatus(String status) {
        if (status == null || status.isEmpty()) return false;
        switch (status) {
            case "PasswordRequired":
            case "PasswordRejected":
            case "ApprovalRequired":
            case "ApprovalTimedOut":
            case "ApprovalInterrupted":
            case "Declined":
            case "ApprovalDenied":
            case "InviteRequired":
            case "Revoked":
            case "Unauthorized":
                return true;
            default:
                return false;
        }
    }

    public static void clearPermit(String hostId) {
        if (hostId == null) return;
        permits.remove(key(hostId));
    }

    public static String clearWarmAuthRejection(String hostId) {
        return hostId == null ? null : authRejections.remove(key(hostId));
    }

    public static String awaitWarmAuthRejection(String hostId, String address, long timeoutMs) {
        if (hostId == null || address == null || address.trim().isEmpty()) return null;
        String normalized = key(hostId);
        String already = authRejections.get(normalized);
        if (already != null) return already;
        PendingPermit pending = pendingPermits.get(normalized);
        if (pending != null && pending.address.equalsIgnoreCase(address)) {
            try {
                pending.task.get(Math.max(100L, timeoutMs), java.util.concurrent.TimeUnit.MILLISECONDS);
            } catch (Exception ignored) {
            }
        }
        return authRejections.get(normalized);
    }

    public static final class ConfirmHost extends IOException {
        public final String fingerprint;
        public ConfirmHost(String fingerprint) { super("Confirm host identity"); this.fingerprint = fingerprint; }
    }

    public static final class CompanionUnreachableException extends IOException {
        public final int port;
        public CompanionUnreachableException(int port, String message) {
            super(message);
            this.port = port;
        }
        public CompanionUnreachableException(int port, Throwable cause) {
            super("Companion service unreachable on port " + port, cause);
            this.port = port;
        }
    }

    private static String portKey(String hostId, String address) {
        return "port:" + key(hostId) + "@" + address.toLowerCase(Locale.ROOT);
    }

    public static int deriveCompanionPort(int httpPort, int advertisedCompanionPort) {
        if (advertisedCompanionPort >= 1 && advertisedCompanionPort <= 65535) {
            return advertisedCompanionPort;
        }
        if (httpPort >= 1 && httpPort <= 65535
                && httpPort != com.limelight.nvstream.http.NvHTTP.DEFAULT_HTTP_PORT
                && httpPort != 47989) {
            int derived = httpPort - com.limelight.nvstream.http.NvHTTP.DEFAULT_HTTP_PORT + DEFAULT_PORT;
            if (derived >= 1 && derived <= 65535) {
                return derived;
            }
        }
        return DEFAULT_PORT;
    }

    public static void noteCompanionPort(String hostId, String address, int port) {
        if (hostId == null || address == null) return;
        // Zero means the server did not advertise a port. Reject malformed explicit hints.
        if (port != 0) discoveredPorts.put(portKey(hostId, address),
                port >= 1 && port <= 65535 ? port : DEFAULT_PORT);
    }

    public static void noteVerifiedCompanionPort(Context context, String hostId, String address, int port) {
        if (hostId == null || address == null || port < 1 || port > 65535 ||
                com.limelight.nvstream.http.ComputerDetails.isLoopbackAddress(address)) return;
        noteCompanionPort(hostId, address, port);
        android.content.SharedPreferences prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        if (!prefs.contains(key(hostId))) return;
        String route = portKey(hostId, address);
        String host = "port:" + key(hostId) + "@";
        if (prefs.getInt(route, 0) != port || prefs.getInt(host, 0) != port) {
            prefs.edit().putInt(route, port).putInt(host, port).apply();
        }
    }

    public static int companionPort(Context context, String hostId, String address) {
        return companionPort(context, hostId, address, 0);
    }

    public static int companionPort(Context context, String hostId, String address, int httpPort) {
        if (com.limelight.nvstream.http.ComputerDetails.isLoopbackAddress(address)) {
            return DEFAULT_PORT;
        }
        int derived = deriveCompanionPort(httpPort, 0);
        if (hostId == null || address == null) {
            return derived;
        }
        String route = portKey(hostId, address);
        Integer hinted = discoveredPorts.get(route);
        if (hinted != null) return hinted;
        if (derived != DEFAULT_PORT) return derived;
        if (context == null) return DEFAULT_PORT;
        android.content.SharedPreferences prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        return prefs.contains(key(hostId))
                ? prefs.getInt(route, prefs.getInt("port:" + key(hostId) + "@", DEFAULT_PORT)) : DEFAULT_PORT;
    }

    public static String discoverKey(Context context, String address, int port) throws IOException {
        try {
            org.json.JSONObject params = new org.json.JSONObject();
            params.put("host", NetHelper.stripIpv6Zone(address));
            params.put("port", port);
            org.json.JSONObject data = com.limelight.piulink.PiuLinkRustBridge.invoke("deviceAccessDiscoverKey", params);
            String key = data.optString("hostKey", "");
            if (key.matches("[A-F0-9]{64}")) {
                return key;
            }
            throw new IOException("Invalid identity response");
        } catch (IOException e) {
            throw e;
        } catch (Exception e) {
            throw new IOException(e.getMessage(), e);
        }
    }

    public static final class AuthRequired extends IOException {
        public final String status;
        public AuthRequired(String status) {
            super("PiuLink connection authorization " + status);
            this.status = status;
        }
    }

    public static int passwordPrompt(String status) {
        switch (status) {
            case "PasswordRequired": return R.string.device_access_password;
            case "PasswordRejected": return R.string.device_access_password_wrong;
            case "ApprovalTimedOut": return R.string.device_approval_timeout;
            case "ApprovalInterrupted": return R.string.device_approval_no_reply;
            default: return 0;
        }
    }

    public static boolean isDeclined(String status) {
        return "Declined".equals(status) || "ApprovalDenied".equals(status);
    }

    public static String shortFingerprint(String fingerprint) {
        if (fingerprint == null) return "";
        String clean = fingerprint.trim().replaceAll("[^0-9A-Fa-f]", "").toUpperCase(Locale.ROOT);
        if (clean.length() < 16) return clean;
        return clean.substring(0, 8) + " · " + clean.substring(8, 16);
    }

    public static void cachePermit(String hostId, String address, String permit) {
        if (hostId == null || address == null || permit == null || permit.isEmpty()) return;
        String normalized = key(hostId);
        authRejections.remove(normalized);
        permits.put(normalized, new SavedPermit(address, permit));
    }

    private static final ConcurrentHashMap<String, String> sessionMethods = new ConcurrentHashMap<>();
    public static String sessionMethod(String hostId) {
        return hostId == null ? "" : sessionMethods.getOrDefault(key(hostId), "");
    }

    private static final class SavedPermit {
        final String address;
        final String value;
        final long expires = SystemClock.elapsedRealtime() + 30000;

        SavedPermit(String address, String value) {
            this.address = address;
            this.value = value;
        }
    }

    private static final class PendingPermit {
        final String address;
        final java.util.concurrent.FutureTask<SavedPermit> task;

        PendingPermit(String address, java.util.concurrent.FutureTask<SavedPermit> task) {
            this.address = address;
            this.task = task;
        }
    }

    private DeviceAccessFlow() { }

    private static String key(String hostId) {
        return hostId.toLowerCase(Locale.ROOT);
    }

    public static String pinnedKey(Context context, String hostId) {
        return hostId == null ? null : context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                .getString(key(hostId), null);
    }

    public static void remember(Context context, String hostId, String hostKey, String address, int port, String permit, String method) {
        String normalized = key(hostId);
        sessionMethods.put(normalized, method);
        authRejections.remove(normalized);
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putString(normalized, hostKey)
                .putInt(portKey(hostId, address), port).apply();
        permits.put(normalized, new SavedPermit(address, permit));
    }

    public static void forget(Context context, String hostId) {
        com.limelight.piulink.transfer.SessionTransferTokens.forget(hostId);
        String normalized = key(hostId);
        android.content.SharedPreferences prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        android.content.SharedPreferences.Editor editor = prefs.edit().remove(normalized);
        String prefix = "port:" + normalized + "@";
        for (String route : prefs.getAll().keySet()) if (route.startsWith(prefix)) editor.remove(route);
        editor.apply();
        for (String route : discoveredPorts.keySet()) if (route.startsWith(prefix)) discoveredPorts.remove(route);
        permits.remove(normalized);
        authRejections.remove(normalized);
        sessionMethods.remove(normalized);
    }

    public static DeviceAccessClient.Result authorize(Context context, String address, String pin,
                                                      String password, byte[] invitation) throws Exception {
        return authorize(context, address, pin, password, invitation, false, false);
    }

    public static DeviceAccessClient.Result authorize(Context context, String address, String pin,
            String password, byte[] invitation, boolean askOwner, boolean directAddress) throws Exception {
        return authorize(context, address, DEFAULT_PORT, pin, password, invitation, askOwner, directAddress, null);
    }

    public static DeviceAccessClient.Result authorize(Context context, String address, int port, String pin,
            String password, byte[] invitation, boolean askOwner, boolean directAddress,
            android.os.CancellationSignal cancellation) throws Exception {
        return authorize(context, address, port, pin, password, invitation, askOwner, directAddress, cancellation, true);
    }

    private static DeviceAccessClient.Result authorize(Context context, String address, int port, String pin,
            String password, byte[] invitation, boolean askOwner, boolean directAddress,
            android.os.CancellationSignal cancellation, boolean allowImplicitLocalApproval) throws Exception {
        DeviceAccessKey identity = DeviceAccessKey.openOrCreate(context);
        String cleanHost = NetHelper.stripIpv6Zone(address);
        org.json.JSONObject openParams = new org.json.JSONObject();
        openParams.put("host", cleanHost);
        openParams.put("port", port);
        openParams.put("hostKey", pin);
        org.json.JSONObject opened = com.limelight.piulink.PiuLinkRustBridge.invoke("deviceAccessOpen", openParams);
        if (opened.optBoolean("unavailable", false)) {
            if (cancellation != null && cancellation.isCanceled()) throw new InterruptedException();
            throw new CompanionUnreachableException(port, "Companion service unreachable on port " + port);
        }
        final String sessionId = opened.getString("sessionId");
        if (cancellation != null) {
            cancellation.setOnCancelListener(() -> {
                try {
                    org.json.JSONObject cp = new org.json.JSONObject();
                    cp.put("sessionId", sessionId);
                    com.limelight.piulink.PiuLinkRustBridge.invoke("deviceAccessCancel", cp);
                } catch (Exception ignored) { }
            });
        }
        try {
            if (opened.optBoolean("localLanRoute", false)) {
                if (invitation == null) directAddress = true;
                if (allowImplicitLocalApproval) {
                    askOwner |= password == null;
                }
            }
            String nonce = opened.getString("nonce");
            String clientCertSha256 = opened.getString("clientCertSha256");
            byte[] signature = identity.signChallenge(pin, nonce, clientCertSha256);

            org.json.JSONObject finishParams = new org.json.JSONObject();
            finishParams.put("sessionId", sessionId);
            finishParams.put("devicePubKeyB64", android.util.Base64.encodeToString(identity.getPublicKey(), android.util.Base64.NO_WRAP));
            finishParams.put("signatureB64", android.util.Base64.encodeToString(signature, android.util.Base64.NO_WRAP));
            finishParams.put("deviceName", android.os.Build.MODEL);
            if (password != null) finishParams.put("password", password);
            if (invitation != null) finishParams.put("invitationB64", android.util.Base64.encodeToString(invitation, android.util.Base64.NO_WRAP));
            finishParams.put("askOwner", askOwner);
            finishParams.put("directAddress", directAddress);

            org.json.JSONObject reply = com.limelight.piulink.PiuLinkRustBridge.invoke("deviceAccessFinish", finishParams);
            String status = reply.optString("status", "Unavailable");
            String permit = reply.isNull("launchPermit") ? null : reply.optString("launchPermit", null);
            String method = reply.optString("method", "");
            java.security.cert.X509Certificate hostCert = null;
            String certB64 = reply.optString("hostCertDerB64", "");
            if (!certB64.isEmpty()) {
                byte[] certDer = android.util.Base64.decode(certB64, android.util.Base64.DEFAULT);
                hostCert = (java.security.cert.X509Certificate) java.security.cert.CertificateFactory
                        .getInstance("X.509").generateCertificate(new java.io.ByteArrayInputStream(certDer));
            }
            DeviceAccessClient.Result result = DeviceAccessClient.Result.fromRust(status, permit, hostCert, method);
            if (!"Authorized".equals(result.status)) {
                if (cancellation != null && cancellation.isCanceled()) throw new InterruptedException();
                throw new AuthRequired(result.status);
            }
            return result;
        } finally {
            if (cancellation != null) cancellation.setOnCancelListener(null);
        }
    }

    private static boolean localApprovalRoute(Socket socket) {
        try {
            InetAddress source = socket.getLocalAddress();
            NetworkInterface adapter = NetworkInterface.getByInetAddress(source);
            if (adapter != null) {
                for (InterfaceAddress link : adapter.getInterfaceAddresses()) {
                    if (source.equals(link.getAddress()) && samePrivateLan(source.getAddress(),
                            socket.getInetAddress().getAddress(), link.getNetworkPrefixLength())) return true;
                }
            }
        } catch (SocketException | SecurityException unavailable) {
            // The password and explicit approval choices are still available.
        }
        return false;
    }

    private static boolean isPrivateIpv4(byte[] addr) {
        if (addr == null || addr.length != 4) return false;
        int b0 = addr[0] & 0xff;
        int b1 = addr[1] & 0xff;
        return b0 == 10
                || (b0 == 172 && b1 >= 16 && b1 <= 31)
                || (b0 == 192 && b1 == 168);
    }

    static boolean samePrivateLan(byte[] local, byte[] peer, int prefix) {
        if (!isPrivateIpv4(local) || !isPrivateIpv4(peer) || prefix < 0 || prefix > 32) return false;
        for (int i = 0; i < 4; i++) {
            int bits = Math.max(0, Math.min(8, prefix - 8 * i));
            if (((local[i] ^ peer[i]) & (0xff << (8 - bits)) & 0xff) != 0) return false;
        }
        return true;
    }

    public static void warmLaunchPermit(Context context, String hostId, String address) {
        if (context == null || hostId == null || address == null || address.trim().isEmpty()) return;
        String pin = pinnedKey(context, hostId);
        if (pin == null) return;
        String normalized = key(hostId);
        SavedPermit existing = permits.get(normalized);
        if (existing != null && existing.address.equalsIgnoreCase(address)
                && SystemClock.elapsedRealtime() + 5_000 < existing.expires) {
            return;
        }
        authRejections.remove(normalized);
        Context appContext = context.getApplicationContext();
        PendingPermit created = new PendingPermit(address, new java.util.concurrent.FutureTask<>(() -> {
            try {
                DeviceAccessClient.Result result = authorize(appContext, address, companionPort(appContext, hostId, address), pin,
                        null, null, false, false, null, false);
                sessionMethods.put(normalized, result.method);
                authRejections.remove(normalized);
                SavedPermit permit = new SavedPermit(address, result.launchPermit);
                permits.put(normalized, permit);
                return permit;
            } catch (AuthRequired auth) {
                if (isReauthRequiredStatus(auth.status)) {
                    permits.remove(normalized);
                    authRejections.put(normalized, auth.status);
                }
                com.limelight.LimeLog.warning("DeviceAccessFlow warm permit failed for " + hostId + " (" + address + "): "
                        + auth.getClass().getSimpleName() + ": " + auth.getMessage());
                return null;
            } catch (Exception failure) {
                com.limelight.LimeLog.warning("DeviceAccessFlow warm permit failed for " + hostId + " (" + address
                        + ", companion 48011 — verify PiuLink.Host is running and reachable): "
                        + failure.getClass().getSimpleName() + ": " + failure.getMessage());
                return null;
            }
        }));
        if (pendingPermits.putIfAbsent(normalized, created) != null) {
            return;
        }
        Thread worker = new Thread(() -> {
            try {
                created.task.run();
            } finally {
                pendingPermits.remove(normalized, created);
            }
        }, "PiuLink access warm");
        worker.setDaemon(true);
        worker.start();
    }

    public static String launchPermit(Context context, String hostId, String address, String password) throws Exception {
        return launchPermit(context, hostId, address, password, false);
    }

    public static String launchPermit(Context context, String hostId, String address, String password, boolean askOwner) throws Exception {
        return launchPermit(context, hostId, address, password, askOwner, null);
    }

    public static String launchPermit(Context context, String hostId, String address, String password,
                                      boolean askOwner, android.os.CancellationSignal cancellation) throws Exception {
        String pin = pinnedKey(context, hostId);
        if (pin == null) return null;
        String normalized = key(hostId);
        SavedPermit saved = permits.remove(normalized);
        if (saved != null && saved.address.equalsIgnoreCase(address) && SystemClock.elapsedRealtime() < saved.expires)
            return saved.value;
        if (password == null && !askOwner) {
            PendingPermit pending = pendingPermits.get(normalized);
            if (pending != null && pending.address.equalsIgnoreCase(address)) {
                try {
                    SavedPermit warmed = pending.task.get(2500, java.util.concurrent.TimeUnit.MILLISECONDS);
                    if (warmed != null && SystemClock.elapsedRealtime() < warmed.expires &&
                            permits.remove(normalized, warmed)) {
                        return warmed.value;
                    }
                } catch (java.util.concurrent.TimeoutException timedOut) {
                    com.limelight.LimeLog.warning("DeviceAccessFlow takePermit warmup timed out for " + hostId + " (" + address + ")");
                } catch (java.util.concurrent.ExecutionException failure) {
                    // A failed warmup is retried through the normal authorization path.
                    com.limelight.LimeLog.warning("DeviceAccessFlow takePermit warmup failed for " + hostId + " (" + address + "): "
                            + (failure.getCause() != null ? failure.getCause().getMessage() : failure.getMessage()));
                }
            }
        }
        DeviceAccessClient.Result result = authorize(context, address, companionPort(context, hostId, address), pin,
                password, null, askOwner, false, cancellation, askOwner);
        sessionMethods.put(normalized, result.method);
        authRejections.remove(normalized);
        return result.launchPermit;
    }
}
