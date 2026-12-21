package com.limelight.nvstream.http;

import android.content.Context;
import android.os.Build;
import android.preference.PreferenceManager;

import java.io.FileNotFoundException;
import java.io.IOException;
import java.io.InputStream;
import java.io.Reader;
import java.net.Inet4Address;
import java.net.InetAddress;
import java.net.Proxy;
import java.net.Socket;
import java.security.KeyManagementException;
import java.security.KeyStore;
import java.security.KeyStoreException;
import java.security.NoSuchAlgorithmException;
import java.security.Principal;
import java.security.PrivateKey;
import java.security.SecureRandom;
import java.security.cert.Certificate;
import java.security.cert.CertificateException;
import java.security.cert.X509Certificate;
import java.util.LinkedList;
import java.util.Arrays;
import java.util.UUID;
import java.util.concurrent.TimeUnit;

import javax.net.ssl.HostnameVerifier;
import javax.net.ssl.HttpsURLConnection;
import javax.net.ssl.KeyManager;
import javax.net.ssl.SSLContext;
import javax.net.ssl.SSLHandshakeException;
import javax.net.ssl.SSLPeerUnverifiedException;
import javax.net.ssl.SSLSession;
import javax.net.ssl.SSLSocket;
import javax.net.ssl.SSLSocketFactory;
import javax.net.ssl.TrustManager;
import javax.net.ssl.TrustManagerFactory;
import javax.net.ssl.X509KeyManager;
import javax.net.ssl.X509TrustManager;
import javax.net.SocketFactory;

import org.xmlpull.v1.XmlPullParserException;

import com.limelight.LimeLog;
import com.limelight.nvstream.ConnectionContext;
import com.limelight.nvstream.http.PairingManager.PairState;
import com.limelight.nvstream.jni.MoonBridge;


public class NvHTTP {
    // GameStream responses are connection-close responses. Retaining their TLS sockets in a
    // process-wide pool lets frequent host/app-list probes accumulate half-closed connections
    // on Sunshine and can eventually starve its single HTTPS event loop. Each NvHTTP instance
    // therefore uses a non-retaining pool. TLS session resumption still avoids a full handshake.
    private String uniqueId;

    private static final int DEFAULT_HTTPS_PORT = 48984;
    public static final int DEFAULT_HTTP_PORT = 48989;
    public static final String PREF_CUSTOM_HTTP_PORT = "piulink_custom_http_port";
    public static final int MIN_CUSTOM_PORT = 1024;
    public static final int MAX_CUSTOM_PORT = 65514;

    public static int getConfiguredCustomHttpPort(Context context) {
        if (context == null) return 0;
        int port = PreferenceManager.getDefaultSharedPreferences(context).getInt(PREF_CUSTOM_HTTP_PORT, 0);
        return port >= MIN_CUSTOM_PORT && port <= MAX_CUSTOM_PORT ? port : 0;
    }

    public static int getEffectiveDefaultHttpPort(Context context) {
        int custom = getConfiguredCustomHttpPort(context);
        return custom > 0 ? custom : DEFAULT_HTTP_PORT;
    }
    public static final int SHORT_CONNECTION_TIMEOUT = 3000;
    public static final int LONG_CONNECTION_TIMEOUT = 5000;
    public static final int READ_TIMEOUT = 7000;

    // Print URL and content to logcat on debug builds

    public static final class SimpleUrl {
        final String scheme;
        final String host;
        final int port;
        SimpleUrl(String scheme, String host, int port) {
            this.scheme = scheme;
            this.host = host;
            this.port = port;
        }
        String scheme() { return scheme; }
        String host() { return host; }
        int port() { return port; }
    }

    private SimpleUrl baseUrlHttp;

    private int httpsPort;

    private static final int httpClientLongConnectTimeout = LONG_CONNECTION_TIMEOUT;
    private static final int httpClientOperatorTimeout = 125_000;
    private static final int httpClientShortConnectTimeout = SHORT_CONNECTION_TIMEOUT;

    private X509TrustManager defaultTrustManager;
    private X509TrustManager trustManager;
    private X509KeyManager keyManager;
    private X509Certificate serverCert;
    private SSLSocketFactory sslSocketFactory;

    public void configurePairedCompanion(HttpsURLConnection connection) throws IOException {
        if (serverCert == null) throw new IOException("Pair this Host before controlling displays");
        final X509Certificate pinned = serverCert;
        connection.setSSLSocketFactory(sslSocketFactory);
        connection.setHostnameVerifier((hostname, session) -> {
            try {
                java.security.cert.Certificate[] peerCerts = session.getPeerCertificates();
                return peerCerts.length > 0 && pinned.equals(peerCerts[0]);
            } catch (SSLPeerUnverifiedException error) { return false; }
        });
    }

    public void setSocketFactory(SocketFactory socketFactory) {
        // Pure-Rust networking handles direct TCP/mTLS sockets natively.
    }

    private static X509TrustManager getDefaultTrustManager() {
        try {
            TrustManagerFactory tmf = TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm());
            tmf.init((KeyStore) null);

            for (TrustManager tm : tmf.getTrustManagers()) {
                if (tm instanceof X509TrustManager) {
                    return (X509TrustManager) tm;
                }
            }
        } catch (NoSuchAlgorithmException e) {
            throw new RuntimeException(e);
        } catch (KeyStoreException e) {
            throw new RuntimeException(e);
        }

        throw new IllegalStateException("No X509 trust manager found");
    }

    private void initializeHttpState(final LimelightCryptoProvider cryptoProvider) {
        keyManager = new X509KeyManager() {
            public String chooseClientAlias(String[] keyTypes,
                    Principal[] issuers, Socket socket) { return "Limelight-RSA"; }
            public String chooseServerAlias(String keyType, Principal[] issuers,
                    Socket socket) { return null; }
            public X509Certificate[] getCertificateChain(String alias) {
                return new X509Certificate[] {cryptoProvider.getClientCertificate()};
            }
            public String[] getClientAliases(String keyType, Principal[] issuers) { return null; }
            public PrivateKey getPrivateKey(String alias) {
                return cryptoProvider.getClientPrivateKey();
            }
            public String[] getServerAliases(String keyType, Principal[] issuers) { return null; }
        };

        defaultTrustManager = getDefaultTrustManager();
        trustManager = new X509TrustManager() {
            public X509Certificate[] getAcceptedIssuers() {
                return new X509Certificate[0];
            }
            public void checkClientTrusted(X509Certificate[] certs, String authType) {
                throw new IllegalStateException("Should never be called");
            }
            public void checkServerTrusted(X509Certificate[] certs, String authType) throws CertificateException {
                if (serverCert != null) {
                    if (certs.length == 0 || !serverCert.equals(certs[0])) {
                        throw new CertificateException("Host certificate mismatch");
                    }
                    return;
                }
                defaultTrustManager.checkServerTrusted(certs, authType);
            }
        };

        HostnameVerifier hv = new HostnameVerifier() {
            public boolean verify(String hostname, SSLSession session) {
                if (serverCert != null) {
                    try {
                        Certificate[] chain = session.getPeerCertificates();
                        return chain.length > 0 && serverCert.equals(chain[0]);
                    } catch (SSLPeerUnverifiedException e) {
                        return false;
                    }
                }
                // Fall back to default HostnameVerifier for validating CA-issued certs
                return HttpsURLConnection.getDefaultHostnameVerifier().verify(hostname, session);
            }
        };

        try {
            SSLContext sc = SSLContext.getInstance("TLS");
            sc.init(new KeyManager[] { keyManager }, new TrustManager[] { trustManager }, new SecureRandom());
            sslSocketFactory = sc.getSocketFactory();
        } catch (NoSuchAlgorithmException | KeyManagementException e) {
            throw new RuntimeException(e);
        }
    }

    public SimpleUrl getHttpsUrl(boolean likelyOnline) throws IOException {
        if (httpsPort == 0) {
            // Fetch the HTTPS port if we don't have it already
            httpsPort = getHttpsPort(openHttpConnectionToString(likelyOnline ? httpClientLongConnectTimeout : httpClientShortConnectTimeout,
                    baseUrlHttp, "serverinfo"));
        }

        return new SimpleUrl("https", baseUrlHttp.host(), httpsPort);
    }
    
    public NvHTTP(ComputerDetails.AddressTuple address, int httpsPort, String uniqueId, X509Certificate serverCert, LimelightCryptoProvider cryptoProvider) throws IOException {
        // Use the same UID for all Moonlight clients so we can quit games
        // started by other Moonlight clients.
        this.uniqueId = "0123456789ABCDEF";

        this.serverCert = serverCert;

        initializeHttpState(cryptoProvider);

        this.httpsPort = httpsPort;

        try {
            // If this is an IPv4-mapped IPv6 address, OkHTTP will choke on it if it's
            // in IPv6 form, because InetAddress.getByName() will return an Inet4Address
            // for what OkHTTP thinks is an IPv6 address. Normalize it into IPv4 form
            // to avoid triggering this bug.
            String addressString = address.address;
            if (addressString.contains(":") && addressString.contains(".")) {
                InetAddress addr = InetAddress.getByName(addressString);
                if (addr instanceof Inet4Address) {
                    addressString = ((Inet4Address)addr).getHostAddress();
                }
            }

            this.baseUrlHttp = new SimpleUrl("http", addressString, address.port);
        } catch (IllegalArgumentException e) {
            // Encapsulate IllegalArgumentException into IOException for callers to handle more easily
            throw new IOException(e);
        }
    }

    public static boolean supportsPiuLinkControl(String serverInfo) throws XmlPullParserException, IOException {
        return "1".equals(getXmlString(serverInfo, "piulink_control", false));
    }

    public static boolean requiresDeviceAccess(String serverInfo) throws IOException, XmlPullParserException {
        return "1".equals(getXmlString(serverInfo, "PiuLinkDeviceAccess", false));
    }

    static String getXmlString(String str, String tagname, boolean throwIfMissing) throws XmlPullParserException, IOException {
        return HostXml.field(str, tagname, throwIfMissing);
    }

    public String getServerInfo(boolean likelyOnline) throws IOException, XmlPullParserException {
        String resp;

        // If we believe the PC is online, give it a little extra time to respond
        int client = likelyOnline ? httpClientLongConnectTimeout : httpClientShortConnectTimeout;
        
        //
        // TODO: Shield Hub uses HTTP for this and is able to get an accurate PairStatus with HTTP.
        // For some reason, we always see PairStatus is 0 over HTTP and only 1 over HTTPS. It looks
        // like there are extra request headers required to make this stuff work over HTTP.
        //

        // When we have a pinned cert, use HTTPS to fetch serverinfo and fall back on cert mismatch
        if (serverCert != null) {
            try {
                try {
                    resp = openHttpConnectionToString(client, getHttpsUrl(likelyOnline), "serverinfo");
                } catch (SSLHandshakeException e) {
                    // Detect if we failed due to a server cert mismatch
                    if (e.getCause() instanceof CertificateException) {
                        // Jump to the GfeHttpResponseException exception handler to retry
                        // over HTTP which will allow us to pair again to update the cert
                        throw new HostHttpResponseException(401, "Server certificate mismatch");
                    }
                    else {
                        throw e;
                    }
                }

                // This will throw an exception if the request came back with a failure status.
                // We want this because it will throw us into the HTTP case if the client is unpaired.
                getServerVersion(resp);
            }
            catch (HostHttpResponseException e) {
                if (e.getErrorCode() == 401) {
                    // Cert validation error - fall back to HTTP
                    return openHttpConnectionToString(client, baseUrlHttp, "serverinfo");
                }

                // If it's not a cert validation error, throw it
                throw e;
            }
            catch (IOException e) {
                // A replaced/reinstalled Host may leave the client with a stale pinned
                // certificate. Depending on the TLS provider, that can surface as a
                // handshake error, peer verification error, reset, or even a read timeout.
                // Serverinfo is public, read-only discovery data, so use HTTP to learn the
                // current pair state and let the normal pairing flow repair the identity.
                LimeLog.warning("HTTPS serverinfo failed for " + baseUrlHttp.host() +
                        "; retrying public serverinfo over HTTP: " +
                        e.getClass().getSimpleName() + ": " + e.getMessage());
                return openHttpConnectionToString(httpClientShortConnectTimeout, baseUrlHttp, "serverinfo");
            }

            return resp;
        }
        else {
            // No pinned cert, so use HTTP
            return openHttpConnectionToString(client, baseUrlHttp, "serverinfo");
        }
    }

    private static ComputerDetails.AddressTuple makeTuple(String address, int port) {
        if (address == null) {
            return null;
        }

        return new ComputerDetails.AddressTuple(address, port);
    }

    public ComputerDetails getComputerDetails(String serverInfo) throws IOException, XmlPullParserException {
        ComputerDetails details = new ComputerDetails();

        details.name = getXmlString(serverInfo, "hostname", false);
        if (details.name == null || details.name.isEmpty()) {
            details.name = "UNKNOWN";
        }

        // UUID is mandatory to determine which machine is responding
        details.uuid = getXmlString(serverInfo, "uniqueid", true);

        details.httpsPort = getHttpsPort(serverInfo);
        String advertisedCompanion = getXmlString(serverInfo, "PiuLinkCompanionPort", false);
        try {
            int port = Integer.parseInt(advertisedCompanion);
            if (port >= 1 && port <= 65535) details.companionPort = port;
        } catch (NumberFormatException ignored) { /* Legacy Hosts use the default companion. */ }

        details.macAddress = getXmlString(serverInfo, "mac", false);

        // FIXME: Do we want to use the current port?
        details.localAddress = makeTuple(getXmlString(serverInfo, "LocalIP", false), baseUrlHttp.port());

        // This is missing on on recent GFE versions, but it's present on Sunshine
        details.externalPort = getExternalPort(serverInfo);
        details.remoteAddress = makeTuple(getXmlString(serverInfo, "ExternalIP", false), details.externalPort);

        details.pairState = getPairState(serverInfo);
        details.runningGameId = getCurrentGame(serverInfo);

        // The MJOLNIR codename was used by GFE but never by any third-party server
        details.deviceAccessRequired = requiresDeviceAccess(serverInfo);
        details.nvidiaServer = getXmlString(serverInfo, "state", true).contains("MJOLNIR");

        // We could reach it so it's online
        details.state = ComputerDetails.State.ONLINE;

        return details;
    }
    
    public ComputerDetails getComputerDetails(boolean likelyOnline) throws IOException, XmlPullParserException {
        return getComputerDetails(getServerInfo(likelyOnline));
    }

    public ComputerDetails getPinnedLanComputerDetails() throws IOException, XmlPullParserException {
        if (serverCert == null) throw new IOException("No paired Host certificate");
        return getComputerDetails(openHttpConnectionToString(httpClientShortConnectTimeout, getHttpsUrl(false), "serverinfo"));
    }

    private String buildFullPath(String path, String query) {
        String base = path.startsWith("/") ? path : ("/" + path);
        StringBuilder sb = new StringBuilder(base);
        sb.append('?');
        if (query != null && !query.isEmpty()) {
            sb.append(query).append('&');
        }
        sb.append("uniqueid=").append(uniqueId).append("&uuid=").append(UUID.randomUUID().toString());
        return sb.toString();
    }

    private String openHttpConnectionToString(int timeoutMs, SimpleUrl baseUrl, String path) throws IOException {
        return openHttpConnectionToString(timeoutMs, baseUrl, path, null);
    }

    private String openHttpConnectionToString(int timeoutMs, SimpleUrl baseUrl, String path, String query) throws IOException {
        String fullPath = buildFullPath(path, query);
        try {
            org.json.JSONObject rpc = new org.json.JSONObject();
            rpc.put("scheme", baseUrl.scheme());
            rpc.put("host", baseUrl.host());
            rpc.put("port", baseUrl.port());
            rpc.put("path", fullPath);
            if ("https".equalsIgnoreCase(baseUrl.scheme()) && serverCert != null) {
                rpc.put("serverCertDerB64", android.util.Base64.encodeToString(
                        serverCert.getEncoded(), android.util.Base64.NO_WRAP));
            }
            String raw = com.limelight.piulink.PiuLinkRustBridge.invoke("rawGameStreamRequest", rpc.toString());
            org.json.JSONObject resp = new org.json.JSONObject(raw);
            if (resp.optBoolean("ok", false)) {
                org.json.JSONObject data = resp.optJSONObject("data");
                if (data != null) {
                    int status = data.optInt("status", 0);
                    if (status >= 200 && status < 300) {
                        return data.optString("body", "");
                    }
                    if (status == 404) {
                        throw new FileNotFoundException(path);
                    }
                    if (status > 0) {
                        String errBody = data.optString("body", "");
                        String errMsg = "HTTP " + status;
                        if (!errBody.isEmpty()) {
                            try {
                                HostXml.field(errBody, "status_message", false);
                            } catch (HostHttpResponseException parsed) {
                                if (parsed.getErrorMessage() != null && !parsed.getErrorMessage().trim().isEmpty()) {
                                    errMsg = parsed.getErrorMessage();
                                }
                            } catch (Exception ignored) {
                            }
                        }
                        throw new HostHttpResponseException(status, errMsg);
                    }
                    if (data.optBoolean("certMismatch", false)) {
                        throw new javax.net.ssl.SSLHandshakeException("Server certificate mismatch");
                    }
                    String err = data.optString("error", "");
                    if (!err.isEmpty()) {
                        throw new IOException(err);
                    }
                }
            }
            throw new IOException("Rust rawGameStreamRequest failed for " + path);
        } catch (IOException ioEx) {
            throw ioEx;
        } catch (Exception e) {
            throw new IOException("NvHTTP Rust request error for " + path + ": " + e.getMessage(), e);
        }
    }

    public String getServerVersion(String serverInfo) throws XmlPullParserException, IOException {
        // appversion is present in all supported GFE versions
        return getXmlString(serverInfo, "appversion", true);
    }

    public PairingManager.PairState getPairState() throws IOException, XmlPullParserException {
        if (serverCert == null) {
            // Preserve the discovery probe used by Android's network-binding retry.
            getPublicServerInfo(true);
            return PairState.NOT_PAIRED;
        }
        return getPairState(openHttpConnectionToString(httpClientLongConnectTimeout, getHttpsUrl(true), "serverinfo"));
    }

    public PairingManager.PairState getPairState(String serverInfo) throws IOException, XmlPullParserException {
        // appversion is present in all supported GFE versions
        return NvHTTP.getXmlString(serverInfo, "PairStatus", true).equals("1") ?
                PairState.PAIRED : PairState.NOT_PAIRED;
    }
    
    private static int parseInt(String value, int fallback) {
        if (value == null) return fallback;
        try {
            return Integer.parseInt(value.trim());
        } catch (NumberFormatException ignored) {
            return fallback;
        }
    }

    private static long parseLong(String value, long fallback) {
        if (value == null) return fallback;
        try {
            return Long.parseLong(value.trim());
        } catch (NumberFormatException ignored) {
            return fallback;
        }
    }

    // Possible meaning of bits
    // Bit 0: H.264 Baseline
    // Bit 1: H.264 High
    // ----
    // Bit 8: HEVC Main
    // Bit 9: HEVC Main10
    // Bit 10: HEVC Main10 4:4:4
    // Bit 11: ???
    public long getServerCodecModeSupport(String serverInfo) throws XmlPullParserException, IOException {
        // ServerCodecModeSupport wasn't present on old GFE versions
        return parseLong(getXmlString(serverInfo, "ServerCodecModeSupport", false), 0);
    }
    
    public String getGfeVersion(String serverInfo) throws XmlPullParserException, IOException {
        // ServerCodecModeSupport wasn't present on old GFE versions
        return getXmlString(serverInfo, "GfeVersion", false);
    }
    
    public boolean supports4K(String serverInfo) throws XmlPullParserException, IOException {
        // Only allow 4K on GFE 3.x. GfeVersion wasn't present on very old versions of GFE.
        String gfeVersionStr = getXmlString(serverInfo, "GfeVersion", false);
        if (gfeVersionStr == null || gfeVersionStr.startsWith("2.")) {
            return false;
        }

        return true;
    }

    public int getCurrentGame(String serverInfo) throws IOException, XmlPullParserException {
        // GFE 2.8 started keeping currentgame set to the last game played. As a result, it no longer
        // has the semantics that its name would indicate. To contain the effects of this change as much
        // as possible, we'll force the current game to zero if the server isn't in a streaming session.
        if (getXmlString(serverInfo, "state", true).endsWith("_SERVER_BUSY")) {
            try { return Integer.parseInt(getXmlString(serverInfo, "currentgame", true)); }
            catch (NumberFormatException invalid) { throw new IOException("Invalid running application ID", invalid); }
        }
        else {
            return 0;
        }
    }

    public int getHttpsPort(String serverInfo) {
        try {
            return parseInt(getXmlString(serverInfo, "HttpsPort", true), DEFAULT_HTTPS_PORT);
        } catch (XmlPullParserException e) {
            e.printStackTrace();
            return DEFAULT_HTTPS_PORT;
        } catch (IOException e) {
            e.printStackTrace();
            return DEFAULT_HTTPS_PORT;
        }
    }

    public int getExternalPort(String serverInfo) {
        // This is an extension which is not present in GFE. It is present for Sunshine to be able
        // to support dynamic HTTP WAN ports without requiring the user to manually enter the port.
        try {
            return parseInt(getXmlString(serverInfo, "ExternalPort", true), baseUrlHttp.port());
        } catch (XmlPullParserException e) {
            // Expected on non-Sunshine servers
            return baseUrlHttp.port();
        } catch (IOException e) {
            e.printStackTrace();
            return baseUrlHttp.port();
        }
    }

    /**
     * Get an app by ID
     * @param appId The ID of the app
     * @see #getAppByName(String) for alternative.
     * @return app details, or null if no app with that ID exists
     */
    public NvApp getAppById(int appId) throws IOException, XmlPullParserException {
        LinkedList<NvApp> appList = getAppList();
        for (NvApp appFromList : appList) {
            if (appFromList.getAppId() == appId) {
                return appFromList;
            }
        }
        return null;
    }

    /**
     * Get an app by name
     * NOTE: It is perfectly valid for multiple apps to have the same name,
     * this function will only return the first one it finds.
     * Consider using getAppById instead.
     * @param appName The name of the app
     * @see #getAppById(int) for alternative.
     * @return app details, or null if no app with that name exists
     */
    public NvApp getAppByName(String appName) throws IOException, XmlPullParserException {
        LinkedList<NvApp> appList = getAppList();
        for (NvApp appFromList : appList) {
            if (appFromList.getAppName().equalsIgnoreCase(appName)) {
                return appFromList;
            }
        }
        return null;
    }

    public static LinkedList<NvApp> getAppListByReader(Reader reader) throws XmlPullParserException, IOException {
        StringBuilder xml = new StringBuilder();
        char[] buffer = new char[8192];
        final int maxCharacters = 4 * 1024 * 1024;
        for (int count; (count = reader.read(buffer)) != -1;) {
            if (count > maxCharacters - xml.length()) throw new XmlPullParserException("Application list exceeds limit");
            xml.append(buffer, 0, count);
        }
        return HostXml.apps(xml.toString());
    }

    public String getAppListRaw() throws IOException {
        return openHttpConnectionToString(httpClientLongConnectTimeout, getHttpsUrl(true), "applist");
    }
    
    public LinkedList<NvApp> getAppList() throws HostHttpResponseException, IOException, XmlPullParserException {
        return HostXml.apps(getAppListRaw());
    }

    public void unpair() throws IOException {
        openHttpConnectionToString(httpClientLongConnectTimeout, baseUrlHttp, "unpair");
    }
    
    public InputStream getBoxArt(NvApp app) throws IOException {
        SimpleUrl httpsUrl = getHttpsUrl(true);
        String fullPath = buildFullPath("appasset",
                "appid=" + app.getAppId() + "&AssetType=2&AssetIdx=0");
        try {
            org.json.JSONObject rpc = new org.json.JSONObject();
            rpc.put("scheme", httpsUrl.scheme());
            rpc.put("host", httpsUrl.host());
            rpc.put("port", httpsUrl.port());
            rpc.put("path", fullPath);
            if (serverCert != null) {
                rpc.put("serverCertDerB64", android.util.Base64.encodeToString(
                        serverCert.getEncoded(), android.util.Base64.NO_WRAP));
            }
            String raw = com.limelight.piulink.PiuLinkRustBridge.invoke("rawGameStreamBytes", rpc.toString());
            org.json.JSONObject resp = new org.json.JSONObject(raw);
            if (resp.optBoolean("ok", false)) {
                org.json.JSONObject data = resp.optJSONObject("data");
                int status = data != null ? data.optInt("status", 0) : 0;
                if (status >= 200 && status < 300) {
                    byte[] bytes = android.util.Base64.decode(
                            data.optString("bodyB64", ""), android.util.Base64.DEFAULT);
                    return new java.io.ByteArrayInputStream(bytes);
                }
                if (status == 404) {
                    throw new FileNotFoundException("appasset");
                }
            }
            throw new IOException("Rust rawGameStreamBytes failed for appasset");
        } catch (IOException ioEx) {
            throw ioEx;
        } catch (Exception e) {
            throw new IOException(e);
        }
    }
    
    public int[] getServerAppVersionQuad(String serverInfo) throws XmlPullParserException, IOException {
        String serverVersion = getServerVersion(serverInfo);
        if (serverVersion == null) {
            throw new IllegalArgumentException("Missing server version field");
        }
        String[] serverVersionSplit = serverVersion.split("\\.");
        if (serverVersionSplit.length != 4) {
            throw new IllegalArgumentException("Malformed server version field: "+serverVersion);
        }
        int[] ret = new int[serverVersionSplit.length];
        for (int i = 0; i < ret.length; i++) {
            ret[i] = Integer.parseInt(serverVersionSplit[i]);
        }
        return ret;
    }

    final private static char[] hexArray = "0123456789ABCDEF".toCharArray();
    private static String bytesToHex(byte[] bytes) {
        char[] hexChars = new char[bytes.length * 2];
        for ( int j = 0; j < bytes.length; j++ ) {
            int v = bytes[j] & 0xFF;
            hexChars[j * 2] = hexArray[v >>> 4];
            hexChars[j * 2 + 1] = hexArray[v & 0x0F];
        }
        return new String(hexChars);
    }
    
    public String getPairedGamepadModes() throws IOException, XmlPullParserException {
        if (serverCert == null) return null;
        String info = openHttpConnectionToString(httpClientLongConnectTimeout, getHttpsUrl(true), "serverinfo");
        return getXmlString(info, "PiuLinkGamepadModes", false);
    }

    public static boolean supportsRequestedGamepad(String requested, String advertised) {
        if (!("auto".equals(requested) || "x360".equals(requested) || "ds4".equals(requested) || "ds5".equals(requested)) ||
                advertised == null) return false;
        for (String mode : advertised.split(",")) {
            if (requested.equals(mode.trim())) return true;
        }
        return false;
    }

    public boolean launchApp(ConnectionContext context, String verb, int appId, boolean enableHdr) throws IOException, XmlPullParserException {
        // Using an FPS value over 60 causes SOPS to default to 720p60,
        // so force it to 0 to ensure the correct resolution is set. We
        // used to use 60 here but that locked the frame rate to 60 FPS
        // on GFE 3.20.3.
        int fps = context.isNvidiaServerSoftware && context.streamConfig.getLaunchRefreshRate() > 60 ?
                0 : context.streamConfig.getLaunchRefreshRate();

        boolean enableSops = context.streamConfig.getSops();
        if (context.isNvidiaServerSoftware) {
            // Using an unsupported resolution (not 720p, 1080p, or 4K) causes
            // GFE to force SOPS to 720p60. This is fine for < 720p resolutions like
            // 360p or 480p, but it is not ideal for 1440p and other resolutions.
            // When we detect an unsupported resolution, disable SOPS unless it's under 720p.
            // FIXME: Detect support resolutions using the serverinfo response, not a hardcoded list
            if (context.negotiatedWidth * context.negotiatedHeight > 1280 * 720 &&
                    context.negotiatedWidth * context.negotiatedHeight != 1920 * 1080 &&
                    context.negotiatedWidth * context.negotiatedHeight != 3840 * 2160) {
                LimeLog.info("Disabling SOPS due to non-standard resolution: "+context.negotiatedWidth+"x"+context.negotiatedHeight);
                enableSops = false;
            }
        }

        String xmlStr = openHttpConnectionToString(httpClientOperatorTimeout, getHttpsUrl(true), verb,
            "appid=" + appId +
            "&mode=" + context.negotiatedWidth + "x" + context.negotiatedHeight + "x" + fps +
            "&additionalStates=1&sops=" + (enableSops ? 1 : 0) +
            "&rikey="+bytesToHex(context.riKey.getEncoded()) +
            "&rikeyid="+context.riKeyId +
            (!enableHdr ? "" : "&hdrMode=1&clientHdrCapVersion=0&clientHdrCapSupportedFlagsInUint32=0&clientHdrCapMetaDataId=NV_STATIC_METADATA_TYPE_1&clientHdrCapDisplayData=0x0x0x0x0x0x0x0x0x0x0") +
            "&localAudioPlayMode=" + (context.streamConfig.getPlayLocalAudio() ? 1 : 0) +
            "&surroundAudioInfo=" + context.streamConfig.getAudioConfiguration().getSurroundAudioInfo() +
            "&remoteControllersBitmap=" + context.streamConfig.getAttachedGamepadMask() +
            "&gcmap=" + context.streamConfig.getAttachedGamepadMask() +
            (context.requestedGamepadMode == null ? "" : "&gamepad=" + context.requestedGamepadMode) +
            "&gcpersist="+(context.streamConfig.getPersistGamepadsAfterDisconnect() ? 1 : 0) +
            "&piulinkPrepared=" + context.streamConfig.getDisplayPreparationId() +
            MoonBridge.getLaunchUrlQueryParameters());
        if ((verb.equals("launch") && !getXmlString(xmlStr, "gamesession", true).equals("0") ||
                (verb.equals("resume") && !getXmlString(xmlStr, "resume", true).equals("0")))) {
            // sessionUrl0 will be missing for older GFE versions
            context.rtspSessionUrl = getXmlString(xmlStr, "sessionUrl0", false);
            return true;
        }
        else {
            return false;
        }
    }
    
    public boolean quitApp() throws IOException, XmlPullParserException {
        return quitApp(false);
    }

    /**
     * Fetches the unauthenticated discovery document without first attempting TLS.
     * Sunshine exposes codec, version, current-app, and port metadata on this endpoint.
     * Commands such as launch and quit still use pinned mutual TLS.
     */
    public String getPublicServerInfo(boolean likelyOnline) throws IOException {
        int client = likelyOnline ? httpClientLongConnectTimeout : httpClientShortConnectTimeout;
        return openHttpConnectionToString(client, baseUrlHttp, "serverinfo");
    }

    public boolean quitAppIfCurrent(int expectedAppId) throws IOException, XmlPullParserException {
        return quitAppIfCurrent(expectedAppId, null);
    }

    public boolean quitAppIfCurrent(int expectedAppId, java.util.function.BooleanSupplier stillCurrent)
            throws IOException, XmlPullParserException {
        if (expectedAppId <= 0 || serverCert == null) return false;
        if (stillCurrent != null && !stillCurrent.getAsBoolean()) return false;
        if (getPairedCurrentGame() != expectedAppId) return false;
        if (stillCurrent != null && !stillCurrent.getAsBoolean()) return false;
        return quitApp(true);
    }

    public int getPairedCurrentGame() throws IOException, XmlPullParserException {
        if (serverCert == null) throw new IOException("Host is not paired");
        String status = openHttpConnectionToString(httpClientLongConnectTimeout, getHttpsUrl(true), "serverinfo");
        return getCurrentGame(status);
    }

    public boolean quitApp(boolean bounded) throws IOException, XmlPullParserException {
        if (serverCert != null && baseUrlHttp != null && baseUrlHttp.host() != null) {
            try {
                org.json.JSONObject p = new org.json.JSONObject();
                p.put("host", baseUrlHttp.host());
                p.put("httpsPort", httpsPort > 0 ? httpsPort : DEFAULT_HTTPS_PORT);
                p.put("serverCertDerB64", android.util.Base64.encodeToString(
                        serverCert.getEncoded(), android.util.Base64.NO_WRAP));
                String raw = com.limelight.piulink.PiuLinkRustBridge.invoke("quitAppDirect", p.toString());
                org.json.JSONObject res = new org.json.JSONObject(raw);
                if (res.optBoolean("ok", false)) {
                    LimeLog.info("NvHTTP.quitApp succeeded via Rust");
                    return true;
                }
            } catch (Exception e) {
                LimeLog.warning("Rust quitAppDirect failed, falling back: " + e.getMessage());
            }
        }
        String xmlStr = openHttpConnectionToString(bounded ? httpClientLongConnectTimeout : httpClientOperatorTimeout, getHttpsUrl(true), "cancel");
        if (getXmlString(xmlStr, "cancel", true).equals("0")) {
            return false;
        }

        // Newer GFE versions will just return success even if quitting fails
        // if we're not the original requestor.
        if (getPairedCurrentGame() != 0) {
            // Generate a synthetic GfeResponseException letting the caller know
            // that they can't kill someone else's stream.
            throw new HostHttpResponseException(599, "");
        }

        return true;
    }

    public void triggerAutoUnlock(String credential) {
        triggerAutoUnlock(credential, com.limelight.piulink.access.DeviceAccessFlow.DEFAULT_PORT);
    }

    public void triggerAutoUnlock(String credential, int companionPort) {
        if (credential == null || credential.isEmpty() || serverCert == null) {
            return;
        }
        try {
            org.json.JSONObject json = new org.json.JSONObject();
            json.put("credential", credential);
            SimpleUrl baseHttpsUrl = getHttpsUrl(true);
            String certB64 = android.util.Base64.encodeToString(
                    serverCert.getEncoded(), android.util.Base64.NO_WRAP);
            org.json.JSONObject rpc = new org.json.JSONObject();
            rpc.put("host", baseHttpsUrl.host());
            rpc.put("port", baseHttpsUrl.port());
            rpc.put("method", "POST");
            rpc.put("path", "/piulink/auto-unlock");
            rpc.put("body", json.toString());
            rpc.put("contentType", "application/json; charset=utf-8");
            rpc.put("serverCertDerB64", certB64);
            org.json.JSONObject resp = new org.json.JSONObject(
                    com.limelight.piulink.PiuLinkRustBridge.invoke("companionHttpsRequest", rpc.toString()));
            int code = resp.optBoolean("ok", false) && resp.optJSONObject("data") != null
                    ? resp.optJSONObject("data").optInt("status", 0)
                    : 0;
            LimeLog.info("triggerAutoUnlock via Rust primary status=" + code);
            if (code == 404 && httpsPort != companionPort) {
                rpc.put("port", companionPort);
                org.json.JSONObject fb = new org.json.JSONObject(
                        com.limelight.piulink.PiuLinkRustBridge.invoke("companionHttpsRequest", rpc.toString()));
                int fbCode = fb.optBoolean("ok", false) && fb.optJSONObject("data") != null
                        ? fb.optJSONObject("data").optInt("status", 0)
                        : 0;
                LimeLog.info("triggerAutoUnlock via Rust companion status=" + fbCode);
            }
        } catch (Exception e) {
            // Best-effort only; never log unlock credentials.
            LimeLog.warning("triggerAutoUnlock failed: " + e.getClass().getSimpleName());
        }
    }

    /**
     * Returns true when the TLS failure indicates the Host rejected our client certificate
     * (e.g., Host pairing state was reset or another build's certificate replaced it).
     */
    public static boolean isClientCertRejected(Throwable error) {
        for (Throwable cur = error; cur != null; cur = cur.getCause()) {
            String msg = cur.getMessage();
            if (msg != null && (msg.contains("TLSV1_ALERT_UNKNOWN_CA")
                    || msg.contains("TLSV1_ALERT_BAD_CERTIFICATE")
                    || msg.contains("BAD_CERTIFICATE")
                    || msg.contains("CERTIFICATE_UNKNOWN")
                    || msg.contains("certificate_unknown"))) {
                return true;
            }
            if (cur instanceof SSLHandshakeException && msg != null
                    && (msg.contains("TLSV1_ALERT_UNKNOWN_CA")
                        || msg.contains("TLSV1_ALERT_BAD_CERTIFICATE")
                        || msg.contains("certificate_unknown"))) {
                return true;
            }
        }
        return false;
    }
}
