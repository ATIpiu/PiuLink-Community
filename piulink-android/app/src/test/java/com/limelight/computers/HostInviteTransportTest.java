package com.limelight.computers;

import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNull;

import java.io.FileNotFoundException;
import java.io.IOException;
import java.net.SocketTimeoutException;
import javax.net.ssl.SSLHandshakeException;
import org.junit.Test;

public class HostInviteTransportTest {
    @Test public void presentationLinkUsesTheBrowserRouteOnly() {
        String fragment = "a".repeat(64) + "." + "b".repeat(64) + ".present";
        String link = "https://self.example:9443/piulink/web#" + fragment;
        assertEquals(9443, HostInvite.parsePresentation(link).getPort());
        assertNull(HostInvite.parsePresentation(link.replace("https:", "http:")));
        assertNull(HostInvite.parsePresentation(link.replace("self.example", "user@self.example")));
        assertNull(HostInvite.parsePresentation(link.replace("/web#", "/web?mode=1#")));
        assertNull(HostInvite.parseUri(link));
    }

    @Test public void customServiceComesFromTheInviteOrigin() {
        String fragment = "/piulink/join#" + new String(new char[64]).replace('\0','a') +
                ".12345678-1234-1234-1234-123456789abc";
        assertEquals("https://self.example:9443/piulink/",
                HostInvite.parse("https://self.example:9443" + fragment).serviceBase);
        assertNull(HostInvite.parseUri("https://user@self.example" + fragment));
        assertNull(HostInvite.parseUri("http://self.example" + fragment));
    }
    @Test public void deviceLinkPreservesIndependentHostAndAdmissionCredentials() {
        String room = new String(new char[64]).replace((char)0, 'a');
        String pin = new String(new char[64]).replace((char)0, 'B');
        String secret = new String(new char[64]).replace((char)0, 'C');
        String base = "https://self.example:9443/piulink/join#" + room +
                ".12345678-1234-1234-1234-123456789abc." + pin + "." + secret + ".";
        HostInvite invite = HostInvite.parse(base + "192.168.1.8~fd7a:115c:a1e0::123");
        assertEquals(room, invite.room);
        assertEquals(pin, invite.hostKey);
        assertEquals(secret, invite.accessSecret);
        assertEquals(0xcc, invite.invitationSecret()[0] & 255);
        assertEquals("192.168.1.8~fd7a:115c:a1e0::123", invite.hints);
        assertTrue(HostInvite.requiresDeviceAccess(HostInvite.parseUri(base)));
        assertNull(HostInvite.parseUri(base + "name.example"));
        assertNull(HostInvite.parseUri(base.replace(pin, "BAD")));
    }

    @Test public void onlyTemporaryFailuresQualifyForRetryOrPairedLanRecovery() {
        assertTrue(HostInvite.isTransient(new IOException("read failed", new SocketTimeoutException())));
        assertTrue(HostInvite.isTransient(new HostInvite.ServiceUnavailable(503)));
        assertFalse(HostInvite.isTransient(new FileNotFoundException("Host offline")));
        assertFalse(HostInvite.isTransient(new IOException("Wrong Host identity")));
        assertFalse(HostInvite.isTransient(new SSLHandshakeException("Invalid certificate")));
    }

    @Test public void cancelStopsFurtherNetworkAttempts() {
        Thread.currentThread().interrupt();
        try { assertFalse(HostInvite.isTransient(new SocketTimeoutException())); }
        finally { Thread.interrupted(); }
    }

    @Test public void parseServerListNormalizesDeduplicatesAndFallsBackToDefaults() {
        java.util.List<String> defaults = HostInvite.parseServerList("");
        assertEquals(2, defaults.size());
        assertEquals("https://47.93.41.226:8443/piulink/", defaults.get(0));
        assertEquals("https://atipiu.org:8443/piulink/", defaults.get(1));

        java.util.List<String> custom = HostInvite.parseServerList(
                "https://relay-a.example:8443, https://relay-b.example/piulink; " +
                "https://RELAY-A.EXAMPLE:8443/piulink/\nhttp://insecure.example\nhttps://relay-c.example/");
        assertEquals(3, custom.size());
        assertEquals("https://relay-a.example:8443/piulink/", custom.get(0));
        assertEquals("https://relay-b.example/piulink/", custom.get(1));
        assertEquals("https://relay-c.example/piulink/", custom.get(2));

        java.util.List<String> caseDedup = HostInvite.parseServerList(
                "https://ATIPIU.ORG:8443\nhttps://atipiu.org:8443/piulink/");
        assertEquals(1, caseDedup.size());
        assertEquals("https://atipiu.org:8443/piulink/", caseDedup.get(0));

        String fragment = "/piulink/join#" + new String(new char[64]).replace('\0', 'a') +
                ".12345678-1234-1234-1234-123456789abc";
        HostInvite invite = HostInvite.parse("https://atipiu.org:8443" + fragment);
        java.util.List<String> candidates = invite.candidateServers(defaults);
        assertEquals(2, candidates.size());
        assertEquals("https://atipiu.org:8443/piulink/", candidates.get(0));
        assertEquals("https://47.93.41.226:8443/piulink/", candidates.get(1));
    }

    @Test public void selectPreferredFailureDoesNotLetSecondaryTlsMaskOfflineOrNetworkErrors() {
        javax.net.ssl.SSLPeerUnverifiedException tlsMismatch =
                new javax.net.ssl.SSLPeerUnverifiedException("Hostname mismatch");
        FileNotFoundException offline = new FileNotFoundException("Host offline");
        SocketTimeoutException timeout = new SocketTimeoutException("Read timed out");
        IOException serverError = new IOException("Directory unavailable");

        assertTrue(HostInvite.isTlsFailure(tlsMismatch));
        assertFalse(HostInvite.isTlsFailure(new javax.net.ssl.SSLException("reset", new java.net.SocketException("reset"))));
        assertTrue(HostInvite.isTransient(new javax.net.ssl.SSLException("timeout", timeout)));

        assertEquals(offline, HostInvite.selectPreferredFailure(java.util.Arrays.asList(tlsMismatch, offline)));
        assertEquals(timeout, HostInvite.selectPreferredFailure(java.util.Arrays.asList(tlsMismatch, timeout)));
        assertEquals(serverError, HostInvite.selectPreferredFailure(java.util.Arrays.asList(tlsMismatch, serverError)));
        assertEquals(tlsMismatch, HostInvite.selectPreferredFailure(java.util.Collections.singletonList(tlsMismatch)));
    }

    @Test public void v1ResolveFailuresSoftFallbackExceptHostIdentityMismatch() {
        HostInvite.HostIdentityMismatch mismatch = new HostInvite.HostIdentityMismatch();
        FileNotFoundException notFound = new FileNotFoundException("Host offline");
        IOException rateLimited = new IOException("Directory unavailable (HTTP 429)");
        HostInvite.ServiceUnavailable serverError = new HostInvite.ServiceUnavailable(503);
        SocketTimeoutException timeout = new SocketTimeoutException("Read timed out");

        assertTrue(HostInvite.shouldFallbackFromResolve(notFound));
        assertTrue(HostInvite.shouldFallbackFromResolve(rateLimited));
        assertTrue(HostInvite.shouldFallbackFromResolve(serverError));
        assertTrue(HostInvite.shouldFallbackFromResolve(timeout));
        assertFalse(HostInvite.shouldFallbackFromResolve(mismatch));
        assertFalse(HostInvite.shouldFallbackFromResolve(new IOException("wrapped", mismatch)));
        assertEquals(mismatch, HostInvite.selectPreferredFailure(java.util.Arrays.asList(notFound, mismatch)));
    }
}
