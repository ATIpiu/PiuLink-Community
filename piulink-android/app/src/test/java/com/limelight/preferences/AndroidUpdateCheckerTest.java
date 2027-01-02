package com.limelight.preferences;

import org.junit.Test;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.junit.Assert.fail;

public class AndroidUpdateCheckerTest {

    private static final String SAMPLE_RELEASE_079 =
            "{\"version\":\"0.7.9\",\"tag\":\"v0.7.9\",\"name\":\"PiuLink-v0.7.9-android-universal.apk\"," +
            "\"bytes\":17781093,\"sha256\":\"7c74bb3606ce334c08d5de249f181e75d55bb6fa859bb88fe54464fa9af0a012\"," +
            "\"mapSha256\":\"a6556afcedc9f6a664b2c256dc66acf68f88266e675af5a7ae5003ea6edaed39\"}";

    @Test
    public void primaryNativeCheckFindsNewerVersion() throws Exception {
        AndroidUpdateChecker.ReleaseInfo info = AndroidUpdateChecker.checkInternal(
                "android-client",
                "0.7.8",
                (ch, inst) -> {
                    assertEquals("android-client", ch);
                    assertEquals("0.7.8", inst);
                    return SAMPLE_RELEASE_079;
                },
                (url, max) -> {
                    throw new AssertionError("fallback should not be invoked when native check succeeds");
                },
                (cat, sig, ch, inst) -> {
                    throw new AssertionError("verifier should not be invoked when native check succeeds");
                },
                AndroidUpdateChecker.ALLOWED_METADATA_ORIGINS);

        assertNotNull(info);
        assertEquals("0.7.9", info.version);
        assertEquals("7c74bb3606ce334c08d5de249f181e75d55bb6fa859bb88fe54464fa9af0a012", info.sha256);
    }

    @Test
    public void returnsNullWhenUpToDateOrNullPayload() throws Exception {
        assertNull(AndroidUpdateChecker.checkInternal(
                "android-client",
                "0.7.9",
                (ch, inst) -> "null",
                (url, max) -> { throw new IOException("unused"); },
                (cat, sig, ch, inst) -> "null",
                AndroidUpdateChecker.ALLOWED_METADATA_ORIGINS));

        assertNull(AndroidUpdateChecker.checkInternal(
                "android-arm64",
                "0.7.9",
                (ch, inst) -> SAMPLE_RELEASE_079,
                (url, max) -> { throw new IOException("unused"); },
                (cat, sig, ch, inst) -> "null",
                AndroidUpdateChecker.ALLOWED_METADATA_ORIGINS));
    }

    @Test
    public void fallsBackToAndroidHttpsAndVerifiedCatalogWhenNativeTransportFails() throws Exception {
        List<String> fetchedUrls = new ArrayList<>();
        AndroidUpdateChecker.ReleaseInfo info = AndroidUpdateChecker.checkInternal(
                "android-arm64",
                "v0.7.8",
                (ch, inst) -> {
                    throw new IOException("ureq proxy/dns failure");
                },
                (url, max) -> {
                    fetchedUrls.add(url);
                    if (url.endsWith("channels.json")) {
                        return "{\"android-arm64\":{}}".getBytes(StandardCharsets.UTF_8);
                    }
                    return "deadbeef".getBytes(StandardCharsets.UTF_8);
                },
                (cat, sig, ch, inst) -> {
                    assertEquals("android-arm64", ch);
                    assertEquals("0.7.8", inst);
                    return SAMPLE_RELEASE_079;
                },
                new String[] { "https://piulink.atipiu.org:8443/updates/" });

        assertNotNull(info);
        assertEquals("0.7.9", info.version);
        assertEquals(2, fetchedUrls.size());
        assertEquals("https://piulink.atipiu.org:8443/updates/channels.json", fetchedUrls.get(0));
        assertEquals("https://piulink.atipiu.org:8443/updates/channels.json.sig", fetchedUrls.get(1));
    }

    @Test
    public void failsClosedWhenFallbackSignatureVerificationFails() {
        try {
            AndroidUpdateChecker.checkInternal(
                    "android-client",
                    "0.7.8",
                    (ch, inst) -> { throw new IOException("native failed"); },
                    (url, max) -> "tampered".getBytes(StandardCharsets.UTF_8),
                    (cat, sig, ch, inst) -> { throw new IOException("update catalog signature verification failed"); },
                    new String[] { "https://piulink.atipiu.org:8443/updates/" });
            fail("Expected IOException when signature verification fails");
        } catch (IOException expected) {
            assertTrue(expected.getMessage().contains("signature verification failed"));
        }
    }

    @Test
    public void semverComparisonHandlesStandardAndVPrefixedVersions() {
        assertTrue(AndroidUpdateChecker.isNewerVersion("0.7.9", "0.7.8"));
        assertTrue(AndroidUpdateChecker.isNewerVersion("v0.7.10", "0.7.9"));
        assertTrue(AndroidUpdateChecker.isNewerVersion("1.0.0", "0.9.9"));
        assertFalse(AndroidUpdateChecker.isNewerVersion("0.7.9", "0.7.9"));
        assertFalse(AndroidUpdateChecker.isNewerVersion("0.7.8", "0.7.9"));
        assertFalse(AndroidUpdateChecker.isNewerVersion("invalid", "0.7.8"));
    }

    @org.junit.Test public void systemDownloadRequiresExactSignedLength() throws Exception {
        byte[] sample = {1, 2, 3, 4};
        java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
        AndroidUpdateChecker.copyExactPackage(new java.io.ByteArrayInputStream(sample), out, 4);
        org.junit.Assert.assertArrayEquals(sample, out.toByteArray());
        for (long invalid : new long[] {0, 3, 5, Long.MAX_VALUE}) {
            org.junit.Assert.assertThrows(java.io.IOException.class, () ->
                    AndroidUpdateChecker.copyExactPackage(new java.io.ByteArrayInputStream(sample), out, invalid));
        }
    }
}
