package com.limelight.piulink;

import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.io.SequenceInputStream;
import java.net.InetAddress;
import java.net.Socket;
import java.net.SocketAddress;
import java.net.SocketException;
import java.nio.channels.SocketChannel;
import java.security.KeyStore;
import java.security.MessageDigest;
import java.security.PrivateKey;
import java.security.cert.CertificateException;
import java.security.cert.X509Certificate;
import java.util.ArrayList;
import java.util.Collection;
import java.util.Collections;
import java.util.List;
import javax.net.ssl.KeyManagerFactory;
import javax.net.ssl.SSLContext;
import javax.net.ssl.SSLSocket;
import javax.net.ssl.TrustManager;
import javax.net.ssl.X509TrustManager;

/** Both endpoints present their streaming identity and pin the paired peer. */
public final class PairedSocketTls {
    private PairedSocketTls() {}

    public static SSLSocket handshake(Socket socket, Collection<X509Certificate> trusted, boolean client,
                                      X509Certificate identity, PrivateKey privateKey) throws Exception {
        return handshake(socket, null, trusted, client, identity, privateKey);
    }

    public static SSLSocket handshake(Socket socket, InputStream consumed, Collection<X509Certificate> trusted,
                                      boolean client, X509Certificate identity, PrivateKey privateKey) throws Exception {
        if (trusted.isEmpty()) throw new IOException("请先完成串流配对");
        return handshake(socket, consumed, trusted::contains, client, identity, privateKey);
    }

    public static SSLSocket handshakePinnedHost(Socket socket, byte[] hostKey, X509Certificate identity,
                                                PrivateKey privateKey) throws Exception {
        if (hostKey.length != 32) throw new IllegalArgumentException("Invalid host public key pin");
        byte[] pin = hostKey.clone();
        return handshake(socket, null, peer -> MessageDigest.isEqual(pin,
                MessageDigest.getInstance("SHA-256").digest(peer.getPublicKey().getEncoded())), true, identity, privateKey);
    }

    @FunctionalInterface
    private interface CertificatePin {
        boolean accepts(X509Certificate certificate) throws Exception;
    }

    private static SSLSocket handshake(Socket socket, InputStream consumed, CertificatePin pin, boolean client,
                                      X509Certificate identity, PrivateKey privateKey) throws Exception {
        KeyStore store = KeyStore.getInstance(KeyStore.getDefaultType());
        store.load(null, null);
        char[] password = new char[0];
        store.setKeyEntry("piulink", privateKey, password, new X509Certificate[] {identity});
        KeyManagerFactory km = KeyManagerFactory.getInstance(KeyManagerFactory.getDefaultAlgorithm());
        km.init(store, password);
        X509TrustManager pins = new X509TrustManager() {
            private void check(X509Certificate[] chain) throws CertificateException {
                if (chain == null || chain.length == 0) throw new CertificateException("Missing peer certificate");
                try {
                    if (!pin.accepts(chain[0])) throw new CertificateException("Peer certificate mismatch");
                } catch (CertificateException failure) {
                    throw failure;
                } catch (Exception failure) {
                    throw new CertificateException("Peer certificate could not be verified", failure);
                }
            }
            public void checkClientTrusted(X509Certificate[] chain, String auth) throws CertificateException { check(chain); }
            public void checkServerTrusted(X509Certificate[] chain, String auth) throws CertificateException { check(chain); }
            public X509Certificate[] getAcceptedIssuers() { return new X509Certificate[0]; }
        };
        SSLContext tls = SSLContext.getInstance("TLS");
        tls.init(km.getKeyManagers(), new TrustManager[] {pins}, null);
        Socket target = consumed != null ? new PrefixedSocket(socket, consumed) : socket;
        SSLSocket secure = (SSLSocket) tls.getSocketFactory().createSocket(target,
                target.getInetAddress().getHostAddress(), target.getPort(), true);
        try {
            secure.setUseClientMode(client);
            if (!client) secure.setNeedClientAuth(true);
            List<String> protocols = new ArrayList<>();
            Collections.addAll(protocols, secure.getEnabledProtocols());
            protocols.retainAll(java.util.Arrays.asList("TLSv1.2", "TLSv1.3"));
            secure.setEnabledProtocols(protocols.toArray(new String[0]));
            secure.startHandshake();
            return secure;
        } catch (Exception failure) {
            secure.close();
            throw failure;
        }
    }

    /** Replays already-peeked header bytes before delegating to the underlying socket. */
    private static final class PrefixedSocket extends Socket {
        private final Socket delegate;
        private final InputStream input;

        PrefixedSocket(Socket delegate, InputStream prefix) throws IOException {
            this.delegate = delegate;
            this.input = new SequenceInputStream(prefix, delegate.getInputStream());
        }

        @Override public InputStream getInputStream() { return input; }
        @Override public OutputStream getOutputStream() throws IOException { return delegate.getOutputStream(); }
        @Override public InetAddress getInetAddress() { return delegate.getInetAddress(); }
        @Override public InetAddress getLocalAddress() { return delegate.getLocalAddress(); }
        @Override public int getPort() { return delegate.getPort(); }
        @Override public int getLocalPort() { return delegate.getLocalPort(); }
        @Override public SocketAddress getRemoteSocketAddress() { return delegate.getRemoteSocketAddress(); }
        @Override public SocketAddress getLocalSocketAddress() { return delegate.getLocalSocketAddress(); }
        @Override public SocketChannel getChannel() { return delegate.getChannel(); }
        @Override public void setTcpNoDelay(boolean on) throws SocketException { delegate.setTcpNoDelay(on); }
        @Override public boolean getTcpNoDelay() throws SocketException { return delegate.getTcpNoDelay(); }
        @Override public void setSoLinger(boolean on, int linger) throws SocketException { delegate.setSoLinger(on, linger); }
        @Override public int getSoLinger() throws SocketException { return delegate.getSoLinger(); }
        @Override public void setSoTimeout(int timeout) throws SocketException { delegate.setSoTimeout(timeout); }
        @Override public int getSoTimeout() throws SocketException { return delegate.getSoTimeout(); }
        @Override public void setSendBufferSize(int size) throws SocketException { delegate.setSendBufferSize(size); }
        @Override public int getSendBufferSize() throws SocketException { return delegate.getSendBufferSize(); }
        @Override public void setReceiveBufferSize(int size) throws SocketException { delegate.setReceiveBufferSize(size); }
        @Override public int getReceiveBufferSize() throws SocketException { return delegate.getReceiveBufferSize(); }
        @Override public void setKeepAlive(boolean on) throws SocketException { delegate.setKeepAlive(on); }
        @Override public boolean getKeepAlive() throws SocketException { return delegate.getKeepAlive(); }
        @Override public void setTrafficClass(int tc) throws SocketException { delegate.setTrafficClass(tc); }
        @Override public int getTrafficClass() throws SocketException { return delegate.getTrafficClass(); }
        @Override public void setReuseAddress(boolean on) throws SocketException { delegate.setReuseAddress(on); }
        @Override public boolean getReuseAddress() throws SocketException { return delegate.getReuseAddress(); }
        @Override public synchronized void close() throws IOException { delegate.close(); }
        @Override public void shutdownInput() throws IOException { delegate.shutdownInput(); }
        @Override public void shutdownOutput() throws IOException { delegate.shutdownOutput(); }
        @Override public boolean isConnected() { return delegate.isConnected(); }
        @Override public boolean isBound() { return delegate.isBound(); }
        @Override public boolean isClosed() { return delegate.isClosed(); }
        @Override public boolean isInputShutdown() { return delegate.isInputShutdown(); }
        @Override public boolean isOutputShutdown() { return delegate.isOutputShutdown(); }
    }
}
