package com.limelight.piulink.access;

import com.limelight.R;
import org.junit.Test;

import static org.junit.Assert.assertEquals;

public class DeviceAccessPromptTest {
    @Test public void customHttpPortPreservesOffsetUnlessCompanionWasAdvertised() {
        assertEquals(48011, DeviceAccessFlow.deriveCompanionPort(48989, 0));
        assertEquals(48011, DeviceAccessFlow.deriveCompanionPort(47989, 0));
        assertEquals(49011, DeviceAccessFlow.deriveCompanionPort(49989, 0));
        assertEquals(50200, DeviceAccessFlow.deriveCompanionPort(49989, 50200));
        assertEquals(48011, DeviceAccessFlow.deriveCompanionPort(0, 0));
        assertEquals(48011, DeviceAccessFlow.deriveCompanionPort(443, 0));
        assertEquals(49011, DeviceAccessFlow.deriveCompanionPort(49989, 65536));
    }

    @Test public void unansweredApprovalRetainsPasswordChoice() {
        assertEquals(R.string.device_approval_timeout, DeviceAccessFlow.passwordPrompt("ApprovalTimedOut"));
        assertEquals(R.string.device_approval_no_reply, DeviceAccessFlow.passwordPrompt("ApprovalInterrupted"));
        assertEquals(R.string.device_access_password, DeviceAccessFlow.passwordPrompt("PasswordRequired"));
        assertEquals(R.string.device_access_password_wrong, DeviceAccessFlow.passwordPrompt("PasswordRejected"));
        assertEquals(0, DeviceAccessFlow.passwordPrompt("Declined"));
        assertEquals(0, DeviceAccessFlow.passwordPrompt("RouteDisabled"));
        assertEquals(0, DeviceAccessFlow.passwordPrompt("RateLimited"));
    }
}
