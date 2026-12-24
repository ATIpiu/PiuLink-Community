package com.limelight.piulink;

import java.net.InetAddress;
import java.util.Locale;

/**
 * Classifies only what PiuLink can observe at its socket boundary. Tailscale's
 * Android VPN does not expose its underlay path (direct IPv4, direct IPv6, or
 * DERP) to other applications, so overlay destinations must remain distinct.
 */
public final class NetworkPathClassifier {
    public enum Path {
        IPV4_DIRECT,
        IPV6_DIRECT,
        TAILSCALE_MANAGED,
        HOSTNAME_UNKNOWN
    }

    private static volatile long lastErrorLogMs = 0L;

    private NetworkPathClassifier() { }

    public static Path classify(String host) {
        return Path.valueOf(classifyName(host));
    }

    public static String classifyName(String host) {
        if (host == null) return "HOSTNAME_UNKNOWN";
        String value = host.trim();
        if (value.isEmpty()) return "HOSTNAME_UNKNOWN";
        if (value.toLowerCase(Locale.ROOT).endsWith(".ts.net")) {
            return "TAILSCALE_MANAGED";
        }
        if (value.startsWith("[") && value.endsWith("]")) {
            value = value.substring(1, value.length() - 1);
        }

        // Never resolve DNS here. This method is called while refreshing the UI,
        // and a hostname may also resolve to a different address than the stream.
        if (!value.contains(":") && !value.matches("[0-9.]+")) {
            return "HOSTNAME_UNKNOWN";
        }

        try {
            byte[] bytes = InetAddress.getByName(value).getAddress();
            if (bytes.length == 4) {
                int first = bytes[0] & 0xff;
                int second = bytes[1] & 0xff;
                return first == 100 && second >= 64 && second <= 127
                        ? "TAILSCALE_MANAGED"
                        : "IPV4_DIRECT";
            }
            if (bytes.length == 16) {
                boolean tailscale = (bytes[0] & 0xff) == 0xfd &&
                        (bytes[1] & 0xff) == 0x7a &&
                        (bytes[2] & 0xff) == 0x11 &&
                        (bytes[3] & 0xff) == 0x5c &&
                        (bytes[4] & 0xff) == 0xa1 &&
                        (bytes[5] & 0xff) == 0xe0;
                return tailscale ? "TAILSCALE_MANAGED" : "IPV6_DIRECT";
            }
        }
        catch (Exception e) {
            long now = System.currentTimeMillis();
            if (now - lastErrorLogMs > 60_000L) {
                lastErrorLogMs = now;
                com.limelight.LimeLog.warning("NetworkPathClassifier failed to parse address: " + e.getClass().getSimpleName());
            }
        }
        return "HOSTNAME_UNKNOWN";
    }
}
