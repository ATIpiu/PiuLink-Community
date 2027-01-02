package com.limelight.binding.crypto;

import static org.junit.Assert.*;
import android.content.Context;
import android.net.ConnectivityManager;
import androidx.test.platform.app.InstrumentationRegistry;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvHTTP;
import java.io.*;
import java.net.*;
import java.security.KeyStore;
import java.security.cert.X509Certificate;
import java.util.UUID;
import java.util.concurrent.*;
import javax.net.ssl.*;
import org.junit.Test;

public class BoundTlsDeviceTest {
    private static final class TemporaryIdentity implements AutoCloseable {
        private final File dir;
        final AndroidCryptoProvider provider;
        TemporaryIdentity(Context app) {
            dir = new File(app.getCacheDir(), "tls-test-" + UUID.randomUUID());
            assertTrue(dir.mkdir());
            provider = new AndroidCryptoProvider(dir);
        }
        public void close() {
            for (String child : new String[]{"client.key", "client.crt"}) {
                File file = new File(dir, child);
                assertTrue(!file.exists() || file.delete());
            }
            assertTrue(dir.delete());
        }
    }

    @Test public void selectedNetworkKeepsMutualTlsAndRejectsWrongPin() throws Exception {
        Context app = InstrumentationRegistry.getInstrumentation().getTargetContext();
        ConnectivityManager cm = (ConnectivityManager) app.getSystemService(Context.CONNECTIVITY_SERVICE);
        var network = cm.getActiveNetwork();
        assertNotNull(network);
        try (TemporaryIdentity host = new TemporaryIdentity(app);
             TemporaryIdentity client = new TemporaryIdentity(app)) {
            X509Certificate pin = host.provider.getClientCertificate();
            X509Certificate peer = client.provider.getClientCertificate();
            assertNotEquals(pin, peer);
            KeyStore keys = KeyStore.getInstance(KeyStore.getDefaultType());
            keys.load(null, null);
            keys.setKeyEntry("loopback", host.provider.getClientPrivateKey(), new char[0], new X509Certificate[]{pin});
            KeyManagerFactory km = KeyManagerFactory.getInstance(KeyManagerFactory.getDefaultAlgorithm());
            km.init(keys, new char[0]);
            KeyStore trust = KeyStore.getInstance(KeyStore.getDefaultType());
            trust.load(null, null);
            trust.setCertificateEntry("peer", peer);
            TrustManagerFactory tm = TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm());
            tm.init(trust);
            SSLContext ctx = SSLContext.getInstance("TLS");
            ctx.init(km.getKeyManagers(), tm.getTrustManagers(), null);
            try (SSLServerSocket listener = (SSLServerSocket) ctx.getServerSocketFactory().createServerSocket(
                    0, 2, InetAddress.getByName("127.0.0.1"))) {
                listener.setNeedClientAuth(true);
                listener.setSoTimeout(5500);
                FutureTask<Boolean> serve = new FutureTask<>(() -> {
                    try (SSLSocket socket = (SSLSocket) listener.accept()) {
                        socket.setSoTimeout(4000);
                        socket.startHandshake();
                        assertEquals(peer, socket.getSession().getPeerCertificates()[0]);
                        BufferedReader reader = new BufferedReader(new InputStreamReader(socket.getInputStream()));
                        assertTrue(reader.readLine().startsWith("GET /serverinfo?"));
                        while (!reader.readLine().isEmpty()) {}
                        String body = "<root status_code=\"200\"><state>TEST_SERVER_BUSY</state><currentgame>17</currentgame></root>";
                        socket.getOutputStream().write(("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: "
                                + body.length() + "\r\n\r\n" + body).getBytes("UTF-8"));
                    }
                    try (SSLSocket wrong = (SSLSocket) listener.accept()) {
                        wrong.setSoTimeout(4000);
                        try { wrong.startHandshake(); }
                        catch (IOException expected) { return true; }
                        return false;
                    }
                });
                new Thread(serve, "test-tls-loopback").start();
                var local = new ComputerDetails.AddressTuple("127.0.0.1", 1);
                NvHTTP http = new NvHTTP(local, listener.getLocalPort(), "test", pin, client.provider);
                http.setDirectNetwork(network);
                assertEquals(17, http.getPairedCurrentGame());
                NvHTTP rejected = new NvHTTP(local, listener.getLocalPort(), "test", peer, client.provider);
                rejected.setDirectNetwork(network);
                try { rejected.getPairedCurrentGame(); fail("wrong pin must not be accepted"); }
                catch (SSLException expected) {}
                assertTrue(serve.get(5, TimeUnit.SECONDS));
            }
        }
    }
}
