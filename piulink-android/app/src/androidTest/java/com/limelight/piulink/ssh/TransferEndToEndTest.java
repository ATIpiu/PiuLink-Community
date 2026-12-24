package com.limelight.piulink.ssh;

import android.content.Context;
import android.util.Base64;

import androidx.test.ext.junit.runners.AndroidJUnit4;
import androidx.test.platform.app.InstrumentationRegistry;

import org.junit.Assume;
import org.junit.Test;
import org.junit.runner.RunWith;

import java.io.InputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;

import static org.junit.Assert.assertFalse;

/** Opt-in device-to-PC SSH shell test. Credentials are supplied only as runner arguments. */
@RunWith(AndroidJUnit4.class)
public final class TransferEndToEndTest {
    @Test public void connectsWithOptInCredentials() throws Exception {
        android.os.Bundle args = InstrumentationRegistry.getArguments();
        String host = args.getString("host");
        String user = args.getString("user");
        String privateKey = args.getString("privateKey");
        String marker = args.getString("marker");
        Assume.assumeTrue("Opt-in credentials not supplied",
                host != null && !host.isEmpty()
                        && user != null && !user.isEmpty()
                        && privateKey != null && !privateKey.isEmpty()
                        && marker != null && !marker.isEmpty());
        assertFalse("host argument required", host.isEmpty());

        Context context = InstrumentationRegistry.getInstrumentation().getTargetContext();
        try (SshConnection ssh = new SshConnection()) {
            ssh.connect(new SshProfile(host, user, 22), Base64.decode(privateKey, Base64.NO_WRAP),
                    context.getSharedPreferences("transfer_e2e_hosts", 0), (endpoint, fingerprint) -> true);
            try (InputStream in = ssh.openShell(true)) {
                OutputStream out = ssh.captureInput();
                ssh.send(out, "echo " + marker + "\r\nexit\r\n");
                byte[] buf = new byte[512];
                in.read(buf);
            }
        }
    }
}
