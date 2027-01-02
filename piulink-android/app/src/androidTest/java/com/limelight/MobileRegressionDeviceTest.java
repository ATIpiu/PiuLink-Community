package com.limelight;

import android.content.Context;

import androidx.test.platform.app.InstrumentationRegistry;

import com.limelight.nvstream.http.NvHTTP;
import com.limelight.piulink.access.DeviceAccessFlow;

import org.junit.Test;

import java.io.IOException;
import java.util.UUID;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

public class MobileRegressionDeviceTest {
    @Test public void recognizePeerAlertsOnly() {
        for (String alert : new String[] {"UnknownCA", "BadCertificate", "CertificateUnknown"}) {
            assertTrue(NvHTTP.isClientCertRejected(new IOException(
                    new IOException("received fatal alert: " + alert))));
            assertTrue(NvHTTP.isClientCertRejected(new IOException("AlertReceived(" + alert + ")")));
        }
        assertFalse(NvHTTP.isClientCertRejected(new IOException("Server certificate mismatch")));
        assertFalse(NvHTTP.isClientCertRejected(new IOException("invalid peer certificate: UnknownCA")));
        assertFalse(NvHTTP.isClientCertRejected(new IOException("received fatal alert: DecodeError")));
    }

    @Test public void verifiedCompanionPortSurvivesLanAddressChange() {
        Context context = InstrumentationRegistry.getInstrumentation().getTargetContext();
        String host = UUID.randomUUID().toString();
        String original = "192.0.2.44";
        String next = "192.0.2.45";
        try {
            DeviceAccessFlow.remember(context, host, "fixture", original, 48011, "fixture", "test");
            DeviceAccessFlow.noteVerifiedCompanionPort(context, host, original, 50126);
            assertEquals(50126, DeviceAccessFlow.companionPort(context, host, next));
            assertEquals(48011, DeviceAccessFlow.companionPort(context, host, "127.0.0.5"));
            assertEquals(48011, DeviceAccessFlow.companionPort(context, host + "2", next));
            DeviceAccessFlow.noteVerifiedCompanionPort(context, host, original, 0);
            assertEquals(50126, DeviceAccessFlow.companionPort(context, host, original));
        } finally {
            DeviceAccessFlow.forget(context, host);
        }
        assertEquals(48011, DeviceAccessFlow.companionPort(context, host, next));
    }

    @Test public void updateProxyCannotAcceptUnsignedMetadata() {
        org.junit.Assert.assertThrows(IOException.class, () ->
                com.limelight.piulink.NativeTunnel.verifyUpdateCatalog(
                        new byte[] {'{', '}'}, new byte[0], "android-client", "0.1.0"));
    }
}
