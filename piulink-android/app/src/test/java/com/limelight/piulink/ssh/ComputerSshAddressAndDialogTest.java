package com.limelight.piulink.ssh;

import com.limelight.nvstream.http.ComputerDetails;

import org.junit.Test;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

public class ComputerSshAddressAndDialogTest {
    @Test
    public void resolveHostAddressSupportsIpv6OnlyRecord() {
        ComputerDetails computer = new ComputerDetails();
        computer.ipv6Address = new ComputerDetails.AddressTuple("2001:db8::42", 47989);
        assertEquals("2001:db8::42", ComputerSsh.resolveHostAddress(computer));
    }

    @Test
    public void resolveHostAddressPrefersActiveManualLocalRemoteOverIpv6AndSkipsEmpty() {
        ComputerDetails computer = new ComputerDetails();
        computer.activeAddress = new ComputerDetails.AddressTuple("", 47989);
        computer.ipv6Address = new ComputerDetails.AddressTuple("2001:db8::42", 47989);
        assertEquals("2001:db8::42", ComputerSsh.resolveHostAddress(computer));

        computer.remoteAddress = new ComputerDetails.AddressTuple("203.0.113.9", 47989);
        assertEquals("203.0.113.9", ComputerSsh.resolveHostAddress(computer));

        computer.localAddress = new ComputerDetails.AddressTuple("192.168.1.20", 47989);
        assertEquals("192.168.1.20", ComputerSsh.resolveHostAddress(computer));

        computer.manualAddress = new ComputerDetails.AddressTuple("10.0.0.5", 47989);
        assertEquals("10.0.0.5", ComputerSsh.resolveHostAddress(computer));

        computer.activeAddress = new ComputerDetails.AddressTuple("192.168.1.99", 47989);
        assertEquals("192.168.1.99", ComputerSsh.resolveHostAddress(computer));

        assertNull(ComputerSsh.resolveHostAddress(null));
        assertNull(ComputerSsh.resolveHostAddress(new ComputerDetails()));
    }

    @Test
    public void dialogUiCallbackBlockedAfterDismissOrActivityTeardown() {
        assertTrue(CompanionTerminalSessionDialog.shouldRunUiCallback(false, false, false, true));
        assertFalse(CompanionTerminalSessionDialog.shouldRunUiCallback(true, false, false, true));
        assertFalse(CompanionTerminalSessionDialog.shouldRunUiCallback(false, false, false, false));
        assertFalse(CompanionTerminalSessionDialog.shouldRunUiCallback(false, true, false, true));
        assertFalse(CompanionTerminalSessionDialog.shouldRunUiCallback(false, false, true, true));
    }
}
