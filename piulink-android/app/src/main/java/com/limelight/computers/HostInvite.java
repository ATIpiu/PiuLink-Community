package com.limelight.computers;

import android.content.Context;
import android.net.Network;
import android.preference.PreferenceManager;
import android.system.Os;
import android.system.OsConstants;
import com.limelight.LimeLog;
import com.limelight.nvstream.http.ComputerDetails.AddressTuple;
import com.limelight.nvstream.http.NvHTTP;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;
import java.io.ByteArrayOutputStream;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.io.InputStream;
import java.io.InterruptedIOException;
import java.net.HttpURLConnection;
import java.net.InetAddress;
import java.net.Proxy;
import java.net.URI;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.ExecutorCompletionService;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

public final class HostInvite {
    public static final String PREF_RENDEZVOUS_SERVERS = "rendezvous_servers";
    public static final String DEFAULT_RENDEZVOUS_SERVERS =
            "https://47.93.41.226:8443/piulink/\nhttps://atipiu.org:8443/piulink/";
    static final String BASE = "https://47.93.41.226:8443/piulink/";
    private static final Pattern FRAGMENT = Pattern.compile("([a-f0-9]{64})\\.([a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12})");
    private static final Pattern ACCESS = Pattern.compile("\\.([A-F0-9]{64})\\.([A-F0-9]{64})\\.([0-9a-fA-F:.~\\[\\]]{0,192})");
    final String room, uuid, serviceBase;
    final String hostKey, accessSecret, hints;
    private HostInvite(URI uri, Matcher match) {
        serviceBase = "https://" + uri.getRawAuthority() + "/piulink/";
        room = match.group(1); uuid = match.group(2);
        Matcher access = ACCESS.matcher(uri.getRawFragment().substring(match.end()));
        if (access.matches()) {
            hostKey = access.group(1); accessSecret = access.group(2); hints = access.group(3);
        } else {
            hostKey = null; accessSecret = null; hints = null;
        }
    }

    public static URI parseUri(String text) {
        if (text == null) return null;
        try {
            URI uri = URI.create(text);
            if (!"https".equals(uri.getScheme()) || uri.getHost() == null || uri.getUserInfo() != null ||
                    uri.getRawQuery() != null || !"/piulink/join".equals(uri.getRawPath()) ||
                    uri.getRawFragment() == null) return null;
            String fragment = uri.getRawFragment();
            Matcher legacy = FRAGMENT.matcher(fragment);
            if (!legacy.lookingAt() || (legacy.end() != fragment.length() &&
                    !ACCESS.matcher(fragment.substring(legacy.end())).matches())) return null;
            return uri;
        } catch (IllegalArgumentException ignored) { return null; }
    }

    public static String deviceId(String text) { return parse(text).uuid; }

    static HostInvite parse(String text) {
        URI uri = parseUri(text);
        if (uri == null) throw new IllegalArgumentException("Invalid Host invitation");
        Matcher match = FRAGMENT.matcher(uri.getRawFragment());
        if (!match.lookingAt()) throw new IllegalArgumentException("Invalid Host invitation");
        return new HostInvite(uri, match);
    }

    static final class ServiceUnavailable extends IOException {
        ServiceUnavailable(int status) { super("Invitation service returned HTTP " + status); }
    }

    static final class HostIdentityMismatch extends IOException {
        HostIdentityMismatch() { super("Wrong Host identity"); }
    }

    static boolean isIdentityMismatch(Throwable failure) {
        for (Throwable cause = failure; cause != null; cause = cause.getCause()) {
            if (cause instanceof HostIdentityMismatch) return true;
        }
        return false;
    }

    /**
     * v1/resolve is strictly an optional direct-route accelerator. Every failure except
     * thread interruption or an explicit hostId mismatch must soft-fallback to v2 P2P signaling.
     */
    static boolean shouldFallbackFromResolve(IOException failure) {
        return !Thread.currentThread().isInterrupted() && !isIdentityMismatch(failure);
    }

    static boolean isTlsFailure(Throwable failure) {
        if (failure == null) return false;
        boolean sawTls = false;
        for (Throwable cause = failure; cause != null; cause = cause.getCause()) {
            if (cause instanceof java.io.InterruptedIOException || cause instanceof java.io.EOFException ||
                    cause instanceof java.net.SocketException || cause instanceof java.net.UnknownHostException) {
                return false;
            }
            if (cause instanceof javax.net.ssl.SSLException) {
                sawTls = true;
            }
        }
        return sawTls;
    }

    static boolean isTransient(IOException failure) {
        if (Thread.currentThread().isInterrupted()) return false;
        for (Throwable cause = failure; cause != null; cause = cause.getCause()) {
            if (cause instanceof ServiceUnavailable || cause instanceof java.io.InterruptedIOException || cause instanceof java.io.EOFException ||
                    cause instanceof java.net.SocketException || cause instanceof java.net.UnknownHostException) return true;
        }
        return false;
    }

    static IOException selectPreferredFailure(List<IOException> failures) {
        IOException mismatch = null;
        IOException offline = null;
        IOException transientFailure = null;
        IOException nonTlsFailure = null;
        IOException firstFailure = null;
        for (IOException io : failures) {
            if (io == null) continue;
            if (firstFailure == null) firstFailure = io;
            if (mismatch == null && isIdentityMismatch(io)) {
                mismatch = io;
            } else if (offline == null && io instanceof FileNotFoundException) {
                offline = io;
            } else if (transientFailure == null && isTransient(io)) {
                transientFailure = io;
            } else if (nonTlsFailure == null && !isTlsFailure(io)) {
                nonTlsFailure = io;
            }
        }
        if (mismatch != null) return mismatch;
        if (offline != null) return offline;
        if (transientFailure != null) return transientFailure;
        if (nonTlsFailure != null) return nonTlsFailure;
        return firstFailure;
    }

    public static boolean requiresDeviceAccess(URI uri) {
        return uri != null && "https".equals(uri.getScheme()) && uri.getRawFragment() != null &&
                uri.getRawFragment().length() > 101;
    }

    public static URI parsePresentation(String text) {
        if (text.length() > 2048) return null;
        try {
            URI uri = URI.create(text);
            String fragment = uri.getRawFragment();
            return "https".equalsIgnoreCase(uri.getScheme()) && uri.getHost() != null && uri.getRawUserInfo() == null &&
                    "/piulink/web".equals(uri.getRawPath()) && uri.getRawQuery() == null && fragment != null &&
                    fragment.matches("[0-9a-f]{64}\\.[0-9a-f]{64}\\.present") ? uri : null;
        } catch (IllegalArgumentException invalid) {
            return null;
        }
    }

    byte[] invitationSecret() {
        if (accessSecret == null) return null;
        byte[] secret = new byte[32];
        for (int index = 0; index < secret.length; index++) {
            secret[index] = (byte)(Character.digit(accessSecret.charAt(index * 2), 16) * 16 +
                    Character.digit(accessSecret.charAt(index * 2 + 1), 16));
        }
        return secret;
    }

    List<AddressTuple> localHints() {
        return localHints(NvHTTP.DEFAULT_HTTP_PORT);
    }

    List<AddressTuple> localHints(int defaultPort) {
        return parseLanHints(hints, defaultPort);
    }

    public static List<AddressTuple> parseLanHints(String hints, int defaultPort) {
        List<AddressTuple> result = new ArrayList<>();
        if (hints == null || hints.isEmpty()) return result;
        String[] addresses = hints.split("~", -1);
        if (addresses.length > 4) return result;
        for (String rawHint : addresses) {
            if (rawHint == null || rawHint.isEmpty() || rawHint.contains("%")) continue;
            String host = rawHint;
            int hintPort = 0;
            if (rawHint.startsWith("[")) {
                int close = rawHint.indexOf(']');
                if (close <= 1) continue;
                host = rawHint.substring(1, close);
                if (close + 1 < rawHint.length()) {
                    if (rawHint.charAt(close + 1) != ':') continue;
                    String portPart = rawHint.substring(close + 2);
                    if (!portPart.matches("\\d{4,5}")) continue;
                    int parsed = Integer.parseInt(portPart);
                    if (parsed < 1024 || parsed > 65514) continue;
                    hintPort = parsed;
                }
            } else {
                int firstColon = rawHint.indexOf(':');
                int lastColon = rawHint.lastIndexOf(':');
                if (firstColon > 0 && firstColon == lastColon) {
                    host = rawHint.substring(0, firstColon);
                    String portPart = rawHint.substring(firstColon + 1);
                    if (!portPart.matches("\\d{4,5}")) continue;
                    int parsed = Integer.parseInt(portPart);
                    if (parsed < 1024 || parsed > 65514) continue;
                    hintPort = parsed;
                }
            }
            InetAddress ip = Os.inet_pton(host.contains(":") ? OsConstants.AF_INET6 : OsConstants.AF_INET, host);
            if (ip == null) continue;
            byte[] bytes = ip.getAddress();
            boolean tailnet = bytes.length == 4 && (bytes[0] & 255) == 100 && (bytes[1] & 255) >= 64 && (bytes[1] & 255) <= 127;
            boolean local = ip.isSiteLocalAddress() || tailnet || (bytes.length == 16 && (bytes[0] & 254) == 252);
            if (local) result.add(new AddressTuple(ip.getHostAddress(), hintPort > 0 ? hintPort : defaultPort));
        }
        return result;
    }

    public static String normalizeServerBase(String raw) {
        if (raw == null) return null;
        String trimmed = raw.trim();
        if (trimmed.isEmpty()) return null;
        try {
            URI uri = URI.create(trimmed);
            if (!"https".equalsIgnoreCase(uri.getScheme()) || uri.getHost() == null ||
                    uri.getRawUserInfo() != null || uri.getRawQuery() != null || uri.getRawFragment() != null) {
                return null;
            }
            String path = uri.getRawPath();
            if (path != null && !path.isEmpty() && !"/".equals(path) &&
                    !"/piulink".equals(path) && !"/piulink/".equals(path)) {
                return null;
            }
            return "https://" + uri.getRawAuthority().toLowerCase(Locale.ROOT) + "/piulink/";
        } catch (IllegalArgumentException ignored) {
            return null;
        }
    }

    public static List<String> parseServerListStrict(String raw) {
        LinkedHashSet<String> servers = new LinkedHashSet<>();
        if (raw != null && !raw.trim().isEmpty()) {
            String[] parts = raw.split("[\\r\\n,;]+");
            for (String part : parts) {
                String normalized = normalizeServerBase(part);
                if (normalized != null) {
                    servers.add(normalized);
                }
            }
        }
        return new ArrayList<>(servers);
    }

    public static List<String> parseServerList(String raw) {
        List<String> parsed = parseServerListStrict(raw);
        if (!parsed.isEmpty()) {
            return parsed;
        }
        return parseServerListStrict(DEFAULT_RENDEZVOUS_SERVERS);
    }

    public static List<String> getConfiguredServers(Context ctx) {
        if (ctx == null) {
            return parseServerList(DEFAULT_RENDEZVOUS_SERVERS);
        }
        String raw = PreferenceManager.getDefaultSharedPreferences(ctx)
                .getString(PREF_RENDEZVOUS_SERVERS, null);
        return parseServerList(raw);
    }

    List<String> candidateServers(List<String> extraServers) {
        LinkedHashSet<String> candidates = new LinkedHashSet<>();
        String primary = normalizeServerBase(serviceBase);
        if (primary != null) {
            candidates.add(primary);
        } else if (serviceBase != null && !serviceBase.isEmpty()) {
            candidates.add(serviceBase);
        }
        List<String> extras = extraServers != null ? extraServers : parseServerList(DEFAULT_RENDEZVOUS_SERVERS);
        for (String extra : extras) {
            String normalized = normalizeServerBase(extra);
            if (normalized != null) {
                candidates.add(normalized);
            }
        }
        if (candidates.isEmpty()) {
            candidates.addAll(parseServerList(DEFAULT_RENDEZVOUS_SERVERS));
        }
        return new ArrayList<>(candidates);
    }

    List<AddressTuple> resolve() throws IOException {
        return resolve(NvHTTP.DEFAULT_HTTP_PORT);
    }

    List<AddressTuple> resolve(int defaultPort) throws IOException {
        return resolveAllConcurrent(defaultPort, parseServerList(DEFAULT_RENDEZVOUS_SERVERS));
    }

    List<AddressTuple> resolve(Context ctx) throws IOException {
        return resolve(ctx, NvHTTP.DEFAULT_HTTP_PORT);
    }

    List<AddressTuple> resolve(Context ctx, int defaultPort) throws IOException {
        return resolveAllConcurrent(defaultPort, getConfiguredServers(ctx));
    }

    List<AddressTuple> resolveAllConcurrent(List<String> extraServers) throws IOException {
        return resolveAllConcurrent(NvHTTP.DEFAULT_HTTP_PORT, extraServers);
    }

    List<AddressTuple> resolveAllConcurrent(int defaultPort, List<String> extraServers) throws IOException {
        List<String> servers = candidateServers(extraServers);
        if (servers.size() == 1) {
            return resolveFromServer(servers.get(0), defaultPort);
        }
        ExecutorService pool = Executors.newFixedThreadPool(servers.size(), runnable -> {
            Thread thread = new Thread(runnable, "PiuLink-ResolveRace");
            thread.setDaemon(true);
            return thread;
        });
        ExecutorCompletionService<List<AddressTuple>> ecs = new ExecutorCompletionService<>(pool);
        List<Future<List<AddressTuple>>> futures = new ArrayList<>(servers.size());
        for (String server : servers) {
            futures.add(ecs.submit(() -> {
                List<AddressTuple> result = resolveFromServer(server, defaultPort);
                if (!result.isEmpty()) {
                    LimeLog.info("PiuLink v1/resolve won by " + server + " (" + result.size() + " addresses)");
                }
                return result;
            }));
        }
        List<IOException> failures = new ArrayList<>(servers.size());
        List<AddressTuple> emptyResult = null;
        try {
            for (int i = 0; i < servers.size(); i++) {
                Future<List<AddressTuple>> done = ecs.take();
                try {
                    List<AddressTuple> result = done.get();
                    if (result != null && !result.isEmpty()) {
                        return result;
                    }
                    emptyResult = result != null ? result : Collections.emptyList();
                } catch (ExecutionException failed) {
                    Throwable cause = failed.getCause();
                    IOException io = cause instanceof IOException
                            ? (IOException) cause
                            : new IOException("Directory lookup failed", cause);
                    failures.add(io);
                }
            }
            if (emptyResult != null) {
                for (IOException failure : failures) {
                    if (isIdentityMismatch(failure)) {
                        throw failure;
                    }
                }
                return emptyResult;
            }
            IOException preferred = selectPreferredFailure(failures);
            throw preferred != null ? preferred : new IOException("Directory unavailable");
        } catch (InterruptedException interrupted) {
            Thread.currentThread().interrupt();
            throw new InterruptedIOException("Interrupted while resolving invitation");
        } finally {
            for (Future<List<AddressTuple>> future : futures) {
                future.cancel(true);
            }
            pool.shutdownNow();
        }
    }

    List<AddressTuple> resolveFromServer(String serverBase, int defaultPort) throws IOException {
        return resolveFromServer(serverBase, defaultPort, null);
    }

    List<AddressTuple> resolveFromServer(String serverBase, int defaultPort, Network boundNetwork) throws IOException {
        URL url = new URL(serverBase + "v1/resolve");
        HttpURLConnection connection = (HttpURLConnection)(boundNetwork != null
                ? boundNetwork.openConnection(url, Proxy.NO_PROXY)
                : url.openConnection(Proxy.NO_PROXY));
        try {
            connection.setInstanceFollowRedirects(false);
            connection.setUseCaches(false);
            connection.setConnectTimeout(4000);
            connection.setReadTimeout(4000);
            connection.setRequestMethod("POST");
            connection.setRequestProperty("Authorization", "Bearer " + room);
            connection.setFixedLengthStreamingMode(0);
            connection.setDoOutput(true);
            connection.getOutputStream().close();
            int status = connection.getResponseCode();
            if (status == 404) throw new FileNotFoundException("Host offline");
            if (status >= 502 && status <= 504) throw new ServiceUnavailable(status);
            if (status != 200) throw new IOException("Directory unavailable (HTTP " + status + ")");
            ByteArrayOutputStream body = new ByteArrayOutputStream();
            try (InputStream input = connection.getInputStream()) {
                byte[] buf = new byte[512];
                int size;
                while ((size = input.read(buf)) != -1) {
                    if (body.size() + size > 4096) throw new IOException("Invalid response");
                    body.write(buf, 0, size);
                }
            }
            JSONObject data = new JSONObject(body.toString(StandardCharsets.UTF_8.name()));
            if (!uuid.equalsIgnoreCase(data.getString("hostId"))) throw new HostIdentityMismatch();
            JSONArray ips = data.getJSONArray("addresses");
            if (ips.length() > 13) throw new IOException("Invalid addresses");
            List<AddressTuple> result = new ArrayList<>();
            for (int i = 0; i < ips.length(); i++) {
                String value = ips.getString(i);
                InetAddress ip = Os.inet_pton(value.contains(":") ? OsConstants.AF_INET6 : OsConstants.AF_INET, value);
                if (ip != null && !ip.isLoopbackAddress() && !ip.isMulticastAddress() &&
                        !ip.isLinkLocalAddress() && !ip.isAnyLocalAddress() &&
                        !com.limelight.utils.NetHelper.isBenchmarkOrFakeIp(ip))
                    result.add(new AddressTuple(ip.getHostAddress(), defaultPort));
            }
            return result;
        } catch (JSONException invalid) {
            throw new IOException("Invalid directory response", invalid);
        } finally {
            connection.disconnect();
        }
    }
}
