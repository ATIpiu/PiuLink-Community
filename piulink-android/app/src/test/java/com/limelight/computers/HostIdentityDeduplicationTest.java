package com.limelight.computers;

import com.limelight.nvstream.http.ComputerDetails;

import org.junit.Rule;
import org.junit.Test;
import org.junit.rules.TemporaryFolder;

import java.io.File;
import java.io.IOException;
import java.math.BigInteger;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.security.Principal;
import java.security.PublicKey;
import java.security.cert.X509Certificate;
import java.util.Arrays;
import java.util.Collections;
import java.util.Date;
import java.util.Set;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;
import static org.junit.Assert.fail;

public class HostIdentityDeduplicationTest {
    @Rule
    public TemporaryFolder temp = new TemporaryFolder();

    private static X509Certificate stubCert(final byte[] encoded) {
        return new X509Certificate() {
            @Override public byte[] getEncoded() { return encoded.clone(); }
            @Override public void checkValidity() {}
            @Override public void checkValidity(Date date) {}
            @Override public int getVersion() { return 3; }
            @Override public BigInteger getSerialNumber() { return BigInteger.ONE; }
            @Override public Principal getIssuerDN() { return null; }
            @Override public Principal getSubjectDN() { return null; }
            @Override public Date getNotBefore() { return new Date(0); }
            @Override public Date getNotAfter() { return new Date(0); }
            @Override public byte[] getTBSCertificate() { return new byte[0]; }
            @Override public byte[] getSignature() { return new byte[0]; }
            @Override public String getSigAlgName() { return "SHA256withRSA"; }
            @Override public String getSigAlgOID() { return ""; }
            @Override public byte[] getSigAlgParams() { return null; }
            @Override public boolean[] getIssuerUniqueID() { return null; }
            @Override public boolean[] getSubjectUniqueID() { return null; }
            @Override public boolean[] getKeyUsage() { return null; }
            @Override public int getBasicConstraints() { return -1; }
            @Override public void verify(PublicKey key) {}
            @Override public void verify(PublicKey key, String sigProvider) {}
            @Override public String toString() { return "StubCert"; }
            @Override public PublicKey getPublicKey() { return null; }
            @Override public boolean hasUnsupportedCriticalExtension() { return false; }
            @Override public Set<String> getCriticalExtensionOIDs() { return Collections.emptySet(); }
            @Override public Set<String> getNonCriticalExtensionOIDs() { return Collections.emptySet(); }
            @Override public byte[] getExtensionValue(String oid) { return null; }
        };
    }

    @Test
    public void uuidNormalizationCollapsesCaseVariants() {
        assertEquals("a1b2c3d4-e5f6-7890-abcd-ef1234567890",
                ComputerDatabaseManager.normalizeUuid("  A1B2C3D4-E5F6-7890-ABCD-EF1234567890 "));
        assertNull(ComputerDatabaseManager.normalizeUuid(null));
    }

    @Test
    public void loopbackProxyDoesNotClobberManualAddress() {
        assertTrue(ComputerDetails.isLoopbackAddress("127.42.10.9"));
        assertTrue(ComputerDetails.isLoopbackAddress("::1"));
        assertTrue(ComputerDetails.isLoopbackAddress("localhost"));
        assertFalse(ComputerDetails.isLoopbackAddress("100.64.0.12"));

        ComputerDetails saved = new ComputerDetails();
        saved.uuid = "host-1";
        saved.manualAddress = new ComputerDetails.AddressTuple("100.64.0.12", 47989);

        ComputerDetails tunnelUpdate = new ComputerDetails();
        tunnelUpdate.uuid = "host-1";
        tunnelUpdate.state = ComputerDetails.State.ONLINE;
        tunnelUpdate.activeAddress = new ComputerDetails.AddressTuple("127.42.10.9", 47989);
        tunnelUpdate.manualAddress = new ComputerDetails.AddressTuple("127.42.10.9", 47989);

        saved.update(tunnelUpdate);

        assertEquals("100.64.0.12", saved.manualAddress.address);
        assertEquals(47989, saved.manualAddress.port);
        assertEquals("127.42.10.9", saved.activeAddress.address);
    }

    @Test
    public void findComputerByServerCertMatchesWhenUuidChanges() {
        X509Certificate certA = stubCert(new byte[]{1, 2, 3, 4});
        X509Certificate certB = stubCert(new byte[]{5, 6, 7, 8});

        ComputerDetails first = new ComputerDetails();
        first.uuid = "old-uuid";
        first.serverCert = certA;

        ComputerDetails second = new ComputerDetails();
        second.uuid = "other-uuid";
        second.serverCert = certB;

        ComputerDetails matched = ComputerDatabaseManager.findComputerByServerCert(
                Arrays.asList(second, first), stubCert(new byte[]{1, 2, 3, 4}));
        assertSame(first, matched);

        assertNull(ComputerDatabaseManager.findComputerByServerCert(
                Arrays.asList(second, first), stubCert(new byte[]{9, 9, 9, 9})));
    }

    @Test
    public void identityManagerPersistsAndReloadsStableUniqueId() throws IOException {
        File dir = temp.newFolder("id-store");
        IdentityManager first = new IdentityManager(dir);
        assertNotNull(first.getUniqueId());
        assertEquals(16, first.getUniqueId().length());

        IdentityManager second = new IdentityManager(dir);
        assertEquals(first.getUniqueId(), second.getUniqueId());

        String persisted = new String(
                Files.readAllBytes(new File(dir, "uniqueid").toPath()),
                StandardCharsets.US_ASCII);
        assertEquals(first.getUniqueId(), persisted);
    }

    @Test
    public void identityManagerFailsInsteadOfReturningTransientIdOnWriteFailure() throws IOException {
        File notADirectory = temp.newFile("occupied-file");
        try {
            new IdentityManager(notADirectory);
            fail("Expected IllegalStateException when uniqueid cannot be persisted");
        } catch (IllegalStateException expected) {
            assertTrue(expected.getMessage().contains("Unable to persist client unique ID"));
        }
    }

    @Test
    public void sameHostnameWithDifferentUuidAndCertDoesNotMergeDistinctHosts() {
        ComputerDetails offlinePc = new ComputerDetails();
        offlinePc.uuid = "11111111-1111-1111-1111-111111111111";
        offlinePc.name = "Office-PC";
        offlinePc.state = ComputerDetails.State.OFFLINE;
        offlinePc.serverCert = stubCert(new byte[]{1, 2, 3, 4});

        ComputerDetails onlinePc = new ComputerDetails();
        onlinePc.uuid = "22222222-2222-2222-2222-222222222222";
        onlinePc.name = "Office-PC";
        onlinePc.state = ComputerDetails.State.ONLINE;
        onlinePc.serverCert = stubCert(new byte[]{5, 6, 7, 8});

        assertFalse(ComputerManagerService.isSameHostIdentity(offlinePc, onlinePc));

        ComputerDetails sameUuidCaseVariant = new ComputerDetails();
        sameUuidCaseVariant.uuid = "11111111-1111-1111-1111-111111111111".toUpperCase();
        sameUuidCaseVariant.name = "Renamed-PC";
        assertTrue(ComputerManagerService.isSameHostIdentity(offlinePc, sameUuidCaseVariant));

        ComputerDetails sameCertRotatedUuid = new ComputerDetails();
        sameCertRotatedUuid.uuid = "33333333-3333-3333-3333-333333333333";
        sameCertRotatedUuid.serverCert = stubCert(new byte[]{1, 2, 3, 4});
        assertTrue(ComputerManagerService.isSameHostIdentity(offlinePc, sameCertRotatedUuid));
    }
}
