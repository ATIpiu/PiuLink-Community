package com.limelight.piulink;

import org.junit.Test;

import java.io.IOException;
import java.net.HttpURLConnection;

import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

public class PairedTlsErrorClassificationTest {
    @Test
    public void identifiesHttp403PairedTlsRequired() {
        assertTrue(DisplayInventoryClient.isPairedTlsRequiredResponse(
                HttpURLConnection.HTTP_FORBIDDEN, "paired_tls_required"));
        assertTrue(DisplayInventoryClient.isPairedTlsRequiredResponse(
                HttpURLConnection.HTTP_FORBIDDEN, "paired_tls_required: client cert mismatch"));
        assertFalse(DisplayInventoryClient.isPairedTlsRequiredResponse(
                HttpURLConnection.HTTP_UNAVAILABLE, "paired_tls_required"));
        assertFalse(DisplayInventoryClient.isPairedTlsRequiredResponse(
                HttpURLConnection.HTTP_FORBIDDEN, "stream_launch_arm_failed"));
    }

    @Test
    public void monitorSelectionClassifiesTypedAndWrappedErrors() {
        DisplayInventoryClient.PairedTlsRequiredException typed =
                new DisplayInventoryClient.PairedTlsRequiredException(
                        "paired_tls_required", "[HTTP_403 / paired_tls_required] Host rejected");
        assertTrue(MonitorSelection.isPairedTlsRequired(typed));
        assertTrue(MonitorSelection.isPairedTlsRequired(new RuntimeException("outer", typed)));
        assertTrue(MonitorSelection.isPairedTlsRequired(
                new IOException("[HTTP_403 / paired_tls_required] Host rejected")));
        assertFalse(MonitorSelection.isPairedTlsRequired(
                new IOException("[HTTP_503 / stream_launch_arm_failed] unavailable")));
        assertFalse(MonitorSelection.isPairedTlsRequired(null));
    }
}
