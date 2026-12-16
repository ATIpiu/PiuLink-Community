package com.limelight.piulink;

/** Bounds automatic recovery to transient stream and transport failures with stepped backoff. */
public final class P2pReconnectPolicy {
    private static final long[] BACKOFF_MS = { 1500L, 3000L, 6000L, 10000L };

    private P2pReconnectPolicy() { }

    public enum TvNetworkStep { WAIT, CONNECT, OFFER_RETRY }

    public static TvNetworkStep tvNetworkStep(boolean hasNetwork, long elapsedMs) {
        if (hasNetwork) return TvNetworkStep.CONNECT;
        return elapsedMs < 12_000 ? TvNetworkStep.WAIT : TvNetworkStep.OFFER_RETRY;
    }

    public static boolean offerManualTvRetry(int errorCode, boolean privatePeerPath,
                                             int priorAttempts, boolean activityFinishing) {
        return errorCode == -1 && privatePeerPath && priorAttempts >= 1 && !activityFinishing;
    }

    public static boolean isRetryableError(int errorCode) {
        switch (errorCode) {
            case -1:
            case -100:
            case -101:
            case -408:
            case -410:
            case -411:
            case -501:
            case -508:
                return true;
            default:
                return false;
        }
    }

    public static boolean shouldRetry(int errorCode, boolean privatePeerPath,
                                      int priorAttempts, boolean activityFinishing) {
        return !activityFinishing &&
                priorAttempts >= 0 &&
                priorAttempts < BACKOFF_MS.length &&
                isRetryableError(errorCode);
    }

    public static long retryDelayMs(int priorAttempts) {
        if (priorAttempts <= 0) return BACKOFF_MS[0];
        if (priorAttempts >= BACKOFF_MS.length) return BACKOFF_MS[BACKOFF_MS.length - 1];
        return BACKOFF_MS[priorAttempts];
    }
}
