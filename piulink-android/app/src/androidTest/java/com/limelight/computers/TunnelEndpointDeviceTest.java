package com.limelight.computers;

import com.limelight.nvstream.http.ComputerDetails.AddressTuple;
import com.limelight.nvstream.http.NvHTTP;
import java.io.IOException;
import org.json.JSONObject;
import org.junit.Test;
import static org.junit.Assert.assertEquals;

public final class TunnelEndpointDeviceTest {
    @Test public void usesActualLoopbackAndRetainsLegacyDefaults() throws Exception {
        String requested = "127.2.3.4";
        AddressTuple fallback = DirectInviteTunnel.boundEndpoint(new JSONObject()
                .put("listenHost", "127.99.8.7").put("httpPort", 59321), requested);
        assertEquals("127.99.8.7", fallback.address);
        assertEquals(59321, fallback.port);
        AddressTuple legacy = DirectInviteTunnel.boundEndpoint(new JSONObject(), requested);
        assertEquals(requested, legacy.address);
        assertEquals(NvHTTP.DEFAULT_HTTP_PORT, legacy.port);
    }

    @Test(expected = IOException.class)
    public void rejectsNonLocalIp() throws Exception {
        DirectInviteTunnel.boundEndpoint(new JSONObject().put("listenHost", "192.0.2.8"), "127.1.2.3");
    }

    @Test(expected = IOException.class)
    public void rejectsInvalidPort() throws Exception {
        DirectInviteTunnel.boundEndpoint(new JSONObject().put("httpPort", 65536), "127.1.2.3");
    }
}
