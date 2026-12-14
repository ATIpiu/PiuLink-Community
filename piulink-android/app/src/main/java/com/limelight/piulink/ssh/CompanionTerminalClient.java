package com.limelight.piulink.ssh;

import android.content.Context;
import android.net.Network;
import com.limelight.binding.PlatformBinding;
import com.limelight.computers.ComputerDatabaseManager;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.piulink.access.DeviceAccessFlow;
import com.limelight.utils.NetHelper;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.net.URLEncoder;
import java.nio.charset.StandardCharsets;
import javax.net.ssl.HttpsURLConnection;
import org.json.JSONException;
import org.json.JSONObject;

/**
 * Paired mTLS REST client for the Companion Remote Terminal API ({@code /v1/terminal/*}).
 */
public final class CompanionTerminalClient {
    private static final int MAX_LIST_BYTES = 512 * 1024;
    private static final int MAX_TRANSCRIPT_BYTES = 2 * 1024 * 1024;
    private static final int MAX_SMALL_BYTES = 64 * 1024;

    private CompanionTerminalClient() { }

    public static final class CompanionHttpException extends IOException {
        public final int statusCode;
        public final String errorCode;
        public final String responseBody;

        public CompanionHttpException(int statusCode, String responseBody) {
            super(CompanionTerminalProtocol.formatUserError(statusCode, responseBody));
            this.statusCode = statusCode;
            this.responseBody = responseBody == null ? "" : responseBody;
            this.errorCode = CompanionTerminalProtocol.parseErrorCode(this.responseBody);
        }
    }

    public static ComputerDetails resolvePairedComputer(Context context, String rawHost,
                                                        String uniqueId, ComputerDetails knownComputer) throws IOException {
        if (knownComputer != null && knownComputer.serverCert != null) return knownComputer;
        String cleanHost = rawHost == null ? "" : NetHelper.stripIpv6Zone(rawHost);
        ComputerDatabaseManager database = new ComputerDatabaseManager(context.getApplicationContext());
        try {
            if (uniqueId != null && !uniqueId.isEmpty()) {
                ComputerDetails byUuid = database.getComputerByUUID(uniqueId);
                if (byUuid != null && byUuid.serverCert != null) return byUuid;
            }
            ComputerDetails matched = null;
            for (ComputerDetails candidate : database.getAllComputers()) {
                if (candidate.serverCert == null) continue;
                for (ComputerDetails.AddressTuple tuple : new ComputerDetails.AddressTuple[] {
                        candidate.activeAddress, candidate.localAddress, candidate.remoteAddress,
                        candidate.manualAddress, candidate.ipv6Address }) {
                    if (tuple != null && !cleanHost.isEmpty()
                            && cleanHost.equalsIgnoreCase(NetHelper.stripIpv6Zone(tuple.address))) {
                        if (matched != null && !matched.uuid.equals(candidate.uuid)) {
                            throw new IOException("Ambiguous Host identity");
                        }
                        matched = candidate;
                    }
                }
            }
            return matched;
        } finally {
            database.close();
        }
    }

    public static CompanionTerminalProtocol.SessionListResponse listSessions(
            Context context, String rawHost, ComputerDetails knownComputer) throws IOException {
        String body = executeJson(context, rawHost, null, knownComputer,
                "/v1/terminal/sessions", "GET", null, 5000, 10000, MAX_LIST_BYTES);
        try {
            return CompanionTerminalProtocol.SessionListResponse.parse(body);
        } catch (JSONException e) {
            throw new IOException("Invalid terminal session list response", e);
        }
    }

    public static CompanionTerminalProtocol.SessionInfo createSession(
            Context context, String rawHost, ComputerDetails knownComputer,
            String mode, String shell, String title, int cols, int rows,
            boolean openLocalWindow) throws IOException {
        byte[] payload = CompanionTerminalProtocol.buildCreateSessionBody(
                mode, shell, title, cols, rows, openLocalWindow);
        int readTimeoutMs = "admin".equalsIgnoreCase(mode) ? 65000 : 15000;
        String body = executeJson(context, rawHost, null, knownComputer,
                "/v1/terminal/sessions", "POST", payload, 7000, readTimeoutMs, MAX_SMALL_BYTES);
        try {
            return CompanionTerminalProtocol.SessionInfo.parse(body);
        } catch (JSONException e) {
            throw new IOException("Invalid create session response", e);
        }
    }

    public static CompanionTerminalProtocol.TranscriptResponse getTranscript(
            Context context, String rawHost, ComputerDetails knownComputer,
            String sessionId) throws IOException {
        String encodedId = encodePathSegment(sessionId);
        String body = executeJson(context, rawHost, null, knownComputer,
                "/v1/terminal/sessions/" + encodedId + "/transcript", "GET", null,
                7000, 15000, MAX_TRANSCRIPT_BYTES);
        try {
            return CompanionTerminalProtocol.TranscriptResponse.parse(body);
        } catch (JSONException e) {
            throw new IOException("Invalid transcript response", e);
        }
    }

    public static boolean openLocalWindow(Context context, String rawHost, String uniqueId,
                                          ComputerDetails knownComputer, String sessionId) throws IOException {
        String encodedId = encodePathSegment(sessionId);
        String body = executeJson(context, rawHost, uniqueId, knownComputer,
                "/v1/terminal/sessions/" + encodedId + "/window", "POST",
                "{}".getBytes(StandardCharsets.UTF_8), 7000, 15000, MAX_SMALL_BYTES);
        try {
            JSONObject obj = new JSONObject(body);
            return obj.optBoolean("localWindowOpen", obj.optBoolean("ok", true));
        } catch (JSONException e) {
            throw new IOException("Invalid open window response", e);
        }
    }

    public static boolean deleteSession(Context context, String rawHost, ComputerDetails knownComputer,
                                        String sessionId, boolean removeHistory) throws IOException {
        String encodedId = encodePathSegment(sessionId);
        String body = executeJson(context, rawHost, null, knownComputer,
                "/v1/terminal/sessions/" + encodedId + "?removeHistory=" + removeHistory,
                "DELETE", null, 7000, 15000, MAX_SMALL_BYTES);
        if (body.trim().isEmpty()) return true;
        try {
            return new JSONObject(body).optBoolean("ok", true);
        } catch (JSONException ignored) {
            return true;
        }
    }

    private static String encodePathSegment(String segment) throws IOException {
        if (segment == null || segment.isEmpty()) throw new IOException("Missing session id");
        try {
            return URLEncoder.encode(segment, "UTF-8").replace("+", "%20");
        } catch (Exception e) {
            throw new IOException("Invalid session id", e);
        }
    }

    private static String executeJson(Context context, String rawHost, String uniqueId,
                                      ComputerDetails knownComputer, String path, String method,
                                      byte[] body, int connectTimeoutMs, int readTimeoutMs,
                                      int maxResponseBytes) throws IOException {
        String cleanHost = NetHelper.stripIpv6Zone(rawHost);
        String authority = NetHelper.formatAuthorityHost(cleanHost);
        ComputerDetails paired = resolvePairedComputer(context, cleanHost, uniqueId, knownComputer);
        if (paired == null || paired.serverCert == null) {
            throw new CompanionHttpException(404, "Host not paired for mTLS companion terminal");
        }
        String hostId = paired.uuid != null ? paired.uuid : (knownComputer != null ? knownComputer.uuid : uniqueId);
        int companionPort = DeviceAccessFlow.companionPort(context, hostId, cleanHost);
        URL url = new URL("https://" + authority + ":" + companionPort + path);
        Network network = NetHelper.getBindableLocalNetworkForAddress(context, cleanHost);
        for (;;) {
            HttpURLConnection connection = (HttpURLConnection) (network == null
                    ? url.openConnection()
                    : network.openConnection(url));
            boolean writing = false;
            try {
                new NvHTTP(new ComputerDetails.AddressTuple(cleanHost, companionPort),
                        0, "", paired.serverCert, PlatformBinding.getCryptoProvider(context))
                        .configurePairedCompanion((HttpsURLConnection) connection);
                connection.setInstanceFollowRedirects(false);
                connection.setUseCaches(false);
                connection.setConnectTimeout(connectTimeoutMs);
                connection.setReadTimeout(readTimeoutMs);
                connection.setRequestMethod(method);
                if (body != null) {
                    connection.setDoOutput(true);
                    connection.setRequestProperty("Content-Type", "application/json; charset=utf-8");
                    connection.setFixedLengthStreamingMode(body.length);
                    try (OutputStream out = connection.getOutputStream()) {
                        writing = true;
                        out.write(body);
                    }
                }
                int status = connection.getResponseCode();
                InputStream stream = (status >= 200 && status < 300)
                        ? connection.getInputStream()
                        : connection.getErrorStream();
                String responseBody;
                try (InputStream in = stream) {
                    responseBody = CompanionTerminalProtocol.readBoundedUtf8(in, maxResponseBytes);
                }
                if (status < 200 || status >= 300) {
                    throw new CompanionHttpException(status, responseBody);
                }
                return responseBody;
            } catch (CompanionHttpException httpError) {
                throw httpError;
            } catch (Exception error) {
                if (!writing && network != null && NetHelper.isNetworkBindingDenied(error)) {
                    NetHelper.noteDirectNetworkBindingDenied(network);
                    network = null;
                    continue;
                }
                if (error instanceof IOException) throw (IOException) error;
                throw new IOException(error);
            } finally {
                connection.disconnect();
            }
        }
    }
}
