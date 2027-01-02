package com.limelight;

import static org.junit.Assert.*;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.ComputerDetails.AddressTuple;
import com.limelight.piulink.access.DeviceAccessFlow;
import org.json.JSONObject;
import org.junit.Test;
import java.util.ArrayList;

public class JointDiagnosticDeviceTest {
    @Test public void preservesAlternatePortsAndLiveTunnel() {
        ComputerDetails pc = new ComputerDetails();
        pc.activeAddress = new AddressTuple("127.0.0.1", 48989);
        pc.remoteAddress = new AddressTuple("203.0.113.4", 49989);
        pc.manualAddress = new AddressTuple("203.0.113.4", 48989);
        pc.ipv6Address = new AddressTuple("[2001:db8::9]", 49989);
        AddressTuple tunnel = new AddressTuple("127.2.3.4", 48989);
        var routes = new ArrayList<>(DiagnosticReport.diagnosticRoutes(pc, tunnel));
        assertEquals(4, routes.size());
        assertEquals(tunnel, routes.get(0));
        assertEquals(49011, DeviceAccessFlow.companionPort(null, "demo", routes.get(2).address, routes.get(2).port));
        assertEquals("2001:db8::9", routes.get(3).address);
    }

    @Test public void matchingReceiptOnlyAndBoundedTimeout() {
        assertTrue(DiagnosticReport.signalDiagnosticHost("2001:db8::2", 49011, new byte[]{1}, "demo", 14000, rpc -> {
            assertEquals("2001:db8::2", rpc.getString("host"));
            assertEquals(4000, rpc.getInt("timeoutMs"));
            assertEquals("AQ==", rpc.getString("serverCertDerB64"));
            assertEquals("demo", new JSONObject(rpc.getString("body")).getString("correlationId"));
            return new JSONObject().put("status", 200).put("body",
                    new JSONObject().put("accepted", true).put("correlationId", "demo").toString());
        }));
        assertFalse(DiagnosticReport.signalDiagnosticHost("127.2.3.4", 48011, new byte[]{1}, "demo", 3000, rpc ->
                new JSONObject().put("status", 200).put("body",
                        new JSONObject().put("accepted", true).put("correlationId", "other").toString())));
    }

    @Test public void missingPinDeadlineAndNetworkFailure() {
        DiagnosticReport.DiagnosticTransport forbidden = rpc -> { throw new AssertionError("unexpected send"); };
        assertFalse(DiagnosticReport.signalDiagnosticHost("127.2.3.4", 48011, null, "demo", 3000, forbidden));
        assertFalse(DiagnosticReport.signalDiagnosticHost("127.2.3.4", 48011, new byte[]{1}, "demo", 1500, forbidden));
        assertFalse(DiagnosticReport.signalDiagnosticHost("127.2.3.4", 48011, new byte[]{1}, "demo", 3500, rpc -> {
            throw new java.net.SocketTimeoutException();
        }));
    }
}
