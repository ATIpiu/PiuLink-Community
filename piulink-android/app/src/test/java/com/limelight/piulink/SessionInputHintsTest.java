package com.limelight.piulink;

import org.json.JSONObject;
import org.junit.Test;

import static org.junit.Assert.*;

public class SessionInputHintsTest {
    @Test
    public void geometryPollThrottlesAndBacksOffOnP2pAndLan() {
        // P2P active / idle / deep-idle
        assertEquals(SessionInputHints.GEOMETRY_POLL_ACTIVE_P2P_MS,
                SessionInputHints.geometryPollDelayMs(true, true, false, 0));
        assertEquals(SessionInputHints.GEOMETRY_POLL_IDLE_P2P_MS,
                SessionInputHints.geometryPollDelayMs(true, false, false, 1));
        assertEquals(SessionInputHints.GEOMETRY_POLL_DEEP_IDLE_P2P_MS,
                SessionInputHints.geometryPollDelayMs(true, false, false, 2));
        assertEquals(SessionInputHints.GEOMETRY_POLL_DEEP_IDLE_P2P_MS,
                SessionInputHints.geometryPollDelayMs(true, false, false, 10));

        // P2P error exponential backoff capped at 5000ms
        assertEquals(1500L, SessionInputHints.geometryPollDelayMs(true, false, true, 1));
        assertEquals(3000L, SessionInputHints.geometryPollDelayMs(true, false, true, 2));
        assertEquals(5000L, SessionInputHints.geometryPollDelayMs(true, false, true, 3));
        assertEquals(5000L, SessionInputHints.geometryPollDelayMs(true, false, true, 8));

        // LAN active / idle / deep-idle
        assertEquals(SessionInputHints.GEOMETRY_POLL_ACTIVE_LAN_MS,
                SessionInputHints.geometryPollDelayMs(false, true, false, 0));
        assertEquals(SessionInputHints.GEOMETRY_POLL_IDLE_LAN_MS,
                SessionInputHints.geometryPollDelayMs(false, false, false, 1));
        assertEquals(SessionInputHints.GEOMETRY_POLL_DEEP_IDLE_LAN_MS,
                SessionInputHints.geometryPollDelayMs(false, false, false, 2));

        // LAN error exponential backoff capped at 4000ms
        assertEquals(1000L, SessionInputHints.geometryPollDelayMs(false, false, true, 1));
        assertEquals(2000L, SessionInputHints.geometryPollDelayMs(false, false, true, 2));
        assertEquals(4000L, SessionInputHints.geometryPollDelayMs(false, false, true, 3));
    }

    @Test
    public void microphonePollStopsWhenUnsupportedOrUsbipAfterInitialCheck() throws Exception {
        JSONObject ok = new JSONObject().put("supported", true).put("active", false);

        // Explicit unsupported flag stops immediately
        assertFalse(SessionInputHints.shouldContinueMicrophonePoll(true, ok, Boolean.TRUE, null));

        // Host explicitly reports microphone unsupported -> stop polling
        assertFalse(SessionInputHints.shouldContinueMicrophonePoll(false, ok, Boolean.FALSE, null));

        // USB/IP backend never uses demand polling -> stop once capability check succeeds
        assertFalse(SessionInputHints.shouldContinueMicrophonePoll(false, ok, Boolean.TRUE, "usbip"));

        // Transient failure (status == null) keeps retrying so capability can be learned
        assertTrue(SessionInputHints.shouldContinueMicrophonePoll(false, null, null, "usbip"));
        assertTrue(SessionInputHints.shouldContinueMicrophonePoll(false, null, null, null));

        // Supported default / WASAPI backend continues polling
        assertTrue(SessionInputHints.shouldContinueMicrophonePoll(false, ok, Boolean.TRUE, null));
        assertTrue(SessionInputHints.shouldContinueMicrophonePoll(false, ok, Boolean.TRUE, "wasapi"));
        assertTrue(SessionInputHints.shouldContinueMicrophonePoll(false, ok, null, null));
    }

    @Test
    public void microphonePollUsesGentleIntervalsOnP2p() {
        assertEquals(SessionInputHints.MIC_POLL_P2P_MS, SessionInputHints.microphonePollDelayMs(true, true));
        assertEquals(SessionInputHints.MIC_POLL_P2P_ERROR_MS, SessionInputHints.microphonePollDelayMs(true, false));
        assertEquals(SessionInputHints.MIC_POLL_LAN_MS, SessionInputHints.microphonePollDelayMs(false, true));
        assertEquals(SessionInputHints.MIC_POLL_LAN_ERROR_MS, SessionInputHints.microphonePollDelayMs(false, false));
        assertTrue(SessionInputHints.MIC_POLL_P2P_MS >= 10_000L);
    }
}
