package com.limelight.piulink.transfer;

import java.util.HashMap;
import java.util.Locale;

/** Pre-Marshmallow authorizations expire when the process exits. No disk fallback. */
public final class SessionTransferTokens {
    static final SessionTransferTokens INSTANCE = new SessionTransferTokens();
    private final HashMap<String, String> tokens = new HashMap<>();

    SessionTransferTokens() {}

    public static void forget(String uuid) {
        INSTANCE.remove(uuid);
    }

    synchronized void remove(String uuid) {
        if (uuid != null) tokens.remove(uuid.trim().toLowerCase(Locale.ROOT));
    }

    synchronized String get(String uuid) {
        return tokens.get(uuid.trim().toLowerCase(Locale.ROOT));
    }

    synchronized void put(String uuid, String token) {
        tokens.put(uuid.trim().toLowerCase(Locale.ROOT), token);
    }

    synchronized boolean hasAny() {
        return !tokens.isEmpty();
    }
}
