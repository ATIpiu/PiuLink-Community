package com.limelight.computers;

import android.system.Os;
import android.system.OsConstants;
import com.limelight.nvstream.http.ComputerDetails.AddressTuple;
import com.limelight.nvstream.http.NvHTTP;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;
import java.io.ByteArrayOutputStream;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.InetAddress;
import java.net.URI;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

public final class HostInvite {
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

    static boolean isTransient(IOException failure) {
        if (Thread.currentThread().isInterrupted()) return false;
        for (Throwable cause = failure; cause != null; cause = cause.getCause()) {
            if (cause instanceof javax.net.ssl.SSLException) return false;
            if (cause instanceof ServiceUnavailable || cause instanceof java.io.InterruptedIOException || cause instanceof java.io.EOFException ||
                    cause instanceof java.net.SocketException || cause instanceof java.net.UnknownHostException) return true;
        }
        return false;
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

    List<AddressTuple> resolve() throws IOException {
        return resolve(NvHTTP.DEFAULT_HTTP_PORT);
    }

    List<AddressTuple> resolve(int defaultPort) throws IOException {
        HttpURLConnection connection = (HttpURLConnection)new URL(serviceBase + "v1/resolve").openConnection();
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
            if (status != 200) throw new IOException("Directory unavailable");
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
            if (!uuid.equalsIgnoreCase(data.getString("hostId"))) throw new IOException("Wrong Host identity");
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
