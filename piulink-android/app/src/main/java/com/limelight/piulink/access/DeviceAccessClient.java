package com.limelight.piulink.access;

import java.security.cert.X509Certificate;

/**
 * Thin result holder for Device Access authorization (network, mTLS, pin verification,
 * and challenge-response framing run in pure Rust `android_app/device_access.rs`).
 */
public final class DeviceAccessClient {
    public static final class Result {
        public final String status;
        public final String method;
        public final String launchPermit;
        public final X509Certificate hostCertificate;

        private Result(String status, String launchPermit, X509Certificate hostCertificate, String method) {
            this.method = method;
            this.hostCertificate = hostCertificate;
            this.status = status;
            this.launchPermit = launchPermit;
        }

        public static Result fromRust(String status, String launchPermit, X509Certificate hostCertificate, String method) {
            return new Result(status, launchPermit, hostCertificate, method);
        }
    }

    private DeviceAccessClient() {}
}
