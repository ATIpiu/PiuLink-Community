package com.limelight.binding.crypto;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

import androidx.test.ext.junit.runners.AndroidJUnit4;
import androidx.test.platform.app.InstrumentationRegistry;

import org.junit.Test;
import org.junit.runner.RunWith;

import java.io.File;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.security.Signature;
import java.security.cert.X509Certificate;
import java.security.interfaces.RSAPublicKey;

@RunWith(AndroidJUnit4.class)
public class AndroidCryptoProviderDeviceTest {
    @Test public void freshIdentityMatchesGameStreamAndReloadPreservesItsBytes() throws Exception {
        File dir = Files.createTempDirectory(InstrumentationRegistry.getInstrumentation()
                .getTargetContext().getCacheDir().toPath(), "client-identity-").toFile();
        File pem = new File(dir, "client.crt");
        File key = new File(dir, "client.key");
        try {
            AndroidCryptoProvider created = new AndroidCryptoProvider(dir);
            X509Certificate cert = created.getClientCertificate();
            assertEquals("CN=NVIDIA GameStream Client", cert.getSubjectX500Principal().getName());
            assertEquals(cert.getSubjectX500Principal(), cert.getIssuerX500Principal());
            assertEquals(3, cert.getVersion());
            assertEquals("1.2.840.113549.1.1.11", cert.getSigAlgOID());
            assertEquals(2048, ((RSAPublicKey) cert.getPublicKey()).getModulus().bitLength());
            assertTrue(cert.getSerialNumber().signum() > 0);
            cert.checkValidity();
            cert.verify(cert.getPublicKey());

            byte[] originalPem = Files.readAllBytes(pem.toPath());
            byte[] originalKey = Files.readAllBytes(key.toPath());
            String pemText = new String(originalPem, StandardCharsets.US_ASCII);
            assertTrue(pemText.startsWith("-----BEGIN CERTIFICATE-----\n"));
            assertTrue(pemText.endsWith("-----END CERTIFICATE-----\n"));

            AndroidCryptoProvider reopened = new AndroidCryptoProvider(dir);
            assertArrayEquals(cert.getEncoded(), reopened.getClientCertificate().getEncoded());
            assertArrayEquals(originalPem, reopened.getPemEncodedClientCertificate());
            assertArrayEquals(originalPem, Files.readAllBytes(pem.toPath()));
            assertArrayEquals(originalKey, Files.readAllBytes(key.toPath()));

            byte[] message = "GameStream pairing".getBytes(StandardCharsets.US_ASCII);
            Signature rsa = Signature.getInstance("SHA256withRSA");
            rsa.initSign(reopened.getClientPrivateKey());
            rsa.update(message);
            byte[] signature = rsa.sign();
            rsa.initVerify(cert.getPublicKey());
            rsa.update(message);
            assertTrue(rsa.verify(signature));
        } finally {
            Files.deleteIfExists(pem.toPath());
            Files.deleteIfExists(key.toPath());
            Files.deleteIfExists(dir.toPath());
        }
    }
}
