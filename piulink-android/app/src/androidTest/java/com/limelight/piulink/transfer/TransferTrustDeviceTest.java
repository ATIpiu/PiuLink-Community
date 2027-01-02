package com.limelight.piulink.transfer;

import org.json.JSONObject;
import org.junit.Test;
import static org.junit.Assert.*;

public class TransferTrustDeviceTest {
    @Test public void onlyExplicitPermanentTrustErrorsShowTheHint() throws Exception {
        String expected = new JSONObject().put("error", "permanent_trust_required").toString();
        assertTrue(RemoteFileBrowserClient.requiresPermanentTrust(403, expected));
        for (int status : new int[]{200, 401, 404, 500}) {
            assertFalse(RemoteFileBrowserClient.requiresPermanentTrust(status, expected));
        }
        for (String other : new String[]{null, "", "permanent_trust_required", "{}",
                new JSONObject().put("error", "access_denied").toString(),
                new JSONObject().put("message", "permanent_trust_required").toString()}) {
            assertFalse(RemoteFileBrowserClient.requiresPermanentTrust(403, other));
        }
    }
}
