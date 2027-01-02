package com.limelight.nvstream.http;

import static org.junit.Assert.*;
import java.io.*;
import java.net.*;
import java.util.concurrent.*;
import javax.net.SocketFactory;
import org.junit.Test;

public class BoundNetworkDeviceTest {
    static final class SelectedSocketFactory extends SocketFactory {
        int calls;
        boolean deny;
        @Override public Socket createSocket() throws IOException {
            calls++;
            if (deny) throw new SocketException("EPERM");
            return new Socket();
        }
        @Override public Socket createSocket(String h, int p) { throw new AssertionError(); }
        @Override public Socket createSocket(String h, int p, InetAddress l, int lp) { throw new AssertionError(); }
        @Override public Socket createSocket(InetAddress h, int p) { throw new AssertionError(); }
        @Override public Socket createSocket(InetAddress h, int p, InetAddress l, int lp) { throw new AssertionError(); }
    }

    @Test public void publicProbeUsesSelectedSocketFirst() throws Exception {
        try (ServerSocket server = new ServerSocket(0, 1, InetAddress.getByName("127.0.0.1"))) {
            server.setSoTimeout(3500);
            FutureTask<String> request = new FutureTask<>(() -> {
                try (Socket client = server.accept()) {
                    client.setSoTimeout(2500);
                    BufferedReader reader = new BufferedReader(new InputStreamReader(client.getInputStream()));
                    String first = reader.readLine();
                    while (!reader.readLine().isEmpty()) {}
                    client.getOutputStream().write(("HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\n<root/>").getBytes("UTF-8"));
                    return first;
                }
            });
            new Thread(request).start();
            NvHTTP http = new NvHTTP(new ComputerDetails.AddressTuple("127.0.0.1", server.getLocalPort()),
                    0, "test", null, null);
            SelectedSocketFactory selected = new SelectedSocketFactory();
            http.setSocketFactory(selected);
            assertEquals("<root/>", http.getPublicServerInfo(true));
            assertTrue(request.get(3, TimeUnit.SECONDS).startsWith("GET /serverinfo?"));
            assertEquals(1, selected.calls);
        }
    }

    @Test public void deniedBindingDoesNotLeakRequestOntoDefaultRoute() throws Exception {
        try (ServerSocket server = new ServerSocket(0, 1, InetAddress.getByName("127.0.0.1"))) {
            server.setSoTimeout(150);
            NvHTTP http = new NvHTTP(new ComputerDetails.AddressTuple("127.0.0.1", server.getLocalPort()),
                    0, "test", null, null);
            SelectedSocketFactory selected = new SelectedSocketFactory();
            selected.deny = true;
            http.setSocketFactory(selected);
            try { http.getPublicServerInfo(false); fail("expected binding denial"); }
            catch (SocketException denied) { assertEquals("EPERM", denied.getMessage()); }
            assertEquals(1, selected.calls);
            try (Socket unexpected = server.accept()) { fail("unbound attempt"); }
            catch (SocketTimeoutException expected) {}
        }
    }
}
