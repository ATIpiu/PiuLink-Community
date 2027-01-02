package com.limelight.piulink;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.os.Build;
import com.limelight.utils.NetHelper;
import com.limelight.nvstream.jni.MoonBridge;

public final class AutoBitrateManager {
    private final Context context;

    public AutoBitrateManager(Context context) {
        this.context = context.getApplicationContext();
    }

    public Session beginSession(String hostAddress, boolean saveDataOnMeteredNetwork,
                                int width, int height, int fps, String tuningMode) {
        StreamPath path = streamPath(context, hostAddress);
        long selectedBudget = MoonBridge.rustAutoBitrateStartup(routeCode(path.route), width, height, fps,
                path.downstreamKbps, saveDataOnMeteredNetwork, tuningCode(tuningMode), path.vpnInvite);
        int budgetKbps = unpackCeilingKbps(selectedBudget);
        int selectedKbps = unpackSelectedKbps(selectedBudget);
        boolean holdQuality = android.preference.PreferenceManager.getDefaultSharedPreferences(context)
                .getBoolean("checkbox_hold_loss_quality", true);
        return new Session(path, budgetKbps, selectedKbps, holdQuality, width, height, fps,
                saveDataOnMeteredNetwork, tuningMode);
    }

    // Rust packs the handshake-selected bitrate in the low 32 bits and the bandwidth
    // ceiling in the high 32 bits.
    static int unpackSelectedKbps(long selectedBudget) {
        return (int) selectedBudget;
    }

    static int unpackCeilingKbps(long selectedBudget) {
        return (int) (selectedBudget >>> 32);
    }

    static final int ROUTE_LOCAL = 0;

    private static int routeCode(String route) {
        if ("local".equals(route)) return ROUTE_LOCAL;
        if ("metered".equals(route)) return 1;
        return 2;
    }

    static boolean isLocalLanRoute(String route, boolean vpnTransport) {
        return routeCode(route) == ROUTE_LOCAL && !vpnTransport;
    }

    private static int tuningCode(String tuningMode) {
        if ("quality".equals(tuningMode)) return 1;
        if ("stable".equals(tuningMode)) return 2;
        return 0;
    }

    static String routeFor(Context context, String address) {
        return streamPath(context, address).route;
    }

    private static final class StreamPath {
        final String route;
        final int downstreamKbps;
        final boolean vpnTransport;
        final boolean vpnInvite;

        StreamPath(String route, int downstreamKbps, boolean vpnTransport, boolean tunnel) {
            this.route = route;
            this.downstreamKbps = downstreamKbps;
            this.vpnTransport = vpnTransport;
            this.vpnInvite = vpnTransport && tunnel;
        }
    }

    private static StreamPath streamPath(Context context, String address) {
        ConnectivityManager manager = (ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE);
        boolean vpn = NetHelper.isActiveNetworkVpn(context);
        boolean tunnel = com.limelight.computers.DirectInviteTunnel.isEndpoint(address);
        boolean literal = address != null && (address.contains(":") || address.matches("[0-9.]+"));
        // Do not perform DNS on the UI thread. A name without verified local routing
        // uses the VPN budget until a concrete on-link endpoint is selected.
        Network lan = !tunnel && literal && vpn ? NetHelper.getBindableLocalNetworkForAddress(context, address) : null;
        Network network = lan != null ? lan : manager == null || Build.VERSION.SDK_INT < 23 ? null : manager.getActiveNetwork();
        Network bound = tunnel ? com.limelight.computers.DirectInviteTunnel.boundNetwork(address) : null;
        if (bound != null) network = bound;
        NetworkCapabilities caps = manager == null || network == null ? null : manager.getNetworkCapabilities(network);
        boolean metered = caps != null ? !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)
                : manager != null && manager.isActiveNetworkMetered();
        boolean local = !tunnel && (vpn ? lan != null : NetHelper.isPrivateHostAddress(address));
        String route = tunnel ? (metered ? "metered" : "remote") : classifyRoute(address, vpn, metered, local);
        return new StreamPath(route, caps == null ? 0 : caps.getLinkDownstreamBandwidthKbps(), usesVpnTransport(vpn, lan != null || bound != null), tunnel);
    }

    static boolean usesVpnTransport(boolean vpnActive, boolean physicalNetworkBound) {
        return vpnActive && !physicalNetworkBound;
    }

    static String classifyRoute(String hostAddress, boolean vpnActive, boolean metered, boolean directLocal) {
        if (metered) return "metered";
        if (NetworkPathClassifier.classify(hostAddress) == NetworkPathClassifier.Path.TAILSCALE_MANAGED) return "private";
        if (directLocal) return "local";
        return vpnActive ? "private" : "remote";
    }

    public static final class Session {
        private final String route;
        private int selectedKbps;
        private int ceilingKbps;
        private final boolean vpnInvite;
        private final int downstreamEstimateKbps;
        private final ThroughputHistory throughputHistory = new ThroughputHistory();
        private final byte[] feedbackState;
        private boolean holdQuality;
        private final boolean vpnTransport;
        private final boolean localLan;
        private final boolean saveDataOnMeteredNetwork;
        private String tuningMode;
        private int modeWidth;
        private int modeHeight;
        private int modeFps;

        private Session(StreamPath path, int budgetKbps, int selectedKbps, boolean holdQuality,
                        int width, int height, int fps, boolean saveDataOnMeteredNetwork,
                        String tuningMode) {
            this.route = path.route;
            this.vpnInvite = path.vpnInvite;
            this.ceilingKbps = budgetKbps;
            this.selectedKbps = selectedKbps;
            this.downstreamEstimateKbps = path.downstreamKbps;
            this.feedbackState = new byte[88];
            this.holdQuality = holdQuality;
            this.vpnTransport = path.vpnTransport;
            this.localLan = isLocalLanRoute(path.route, path.vpnTransport);
            this.saveDataOnMeteredNetwork = saveDataOnMeteredNetwork;
            this.tuningMode = tuningMode;
            this.modeWidth = width;
            this.modeHeight = height;
            this.modeFps = fps;
            if (!MoonBridge.rustAutoBitrateFeedbackInit(feedbackState, path.vpnTransport,
                    selectedKbps, ceilingKbps, holdQuality)) {
                throw new IllegalStateException("Could not initialize Rust bitrate feedback state");
            }
            if (!MoonBridge.rustAutoBitrateFeedbackSetLocalLan(feedbackState, localLan)) {
                throw new IllegalStateException("Could not configure Rust bitrate LAN state");
            }
        }

        /**
         * Recomputes the automatic bitrate budget after a live resolution/FPS change and resets
         * the feedback state for the new mode. Returns the new target bitrate in kbps, or 0 when
         * the mode is unchanged or reinitialization failed.
         */
        public synchronized int reconfigureVideoMode(int width, int height, int fps) {
            if (width <= 0 || height <= 0 || fps <= 0) return 0;
            if (width == modeWidth && height == modeHeight && fps == modeFps) return 0;
            long selectedBudget = MoonBridge.rustAutoBitrateStartup(routeCode(route), width, height, fps,
                    downstreamEstimateKbps, saveDataOnMeteredNetwork, tuningCode(tuningMode), vpnInvite);
            int newCeiling = unpackCeilingKbps(selectedBudget);
            int newStartup = unpackSelectedKbps(selectedBudget);
            if (newCeiling <= 0 || newStartup <= 0 || newStartup > newCeiling) return 0;
            int prevSelected = selectedKbps;
            modeWidth = width;
            modeHeight = height;
            modeFps = fps;
            ceilingKbps = newCeiling;
            selectedKbps = vpnInvite && prevSelected > 0 ? Math.min(newCeiling, prevSelected) : newStartup;
            if (!MoonBridge.rustAutoBitrateFeedbackInit(feedbackState, vpnTransport,
                    selectedKbps, ceilingKbps, holdQuality)) {
                return 0;
            }
            if (!MoonBridge.rustAutoBitrateFeedbackSetLocalLan(feedbackState, localLan)) {
                return 0;
            }
            return selectedKbps;
        }

        public int getSelectedKbps() { return selectedKbps; }
        public int getCeilingKbps() { return ceilingKbps; }
        public boolean isVpnInvite() { return vpnInvite; }
        public synchronized boolean updateTuningMode(String mode) {
            boolean hold = "quality".equals(mode);
            byte[] next = new byte[feedbackState.length];
            if (!MoonBridge.rustAutoBitrateFeedbackInit(next, vpnTransport, selectedKbps, ceilingKbps, hold)
                    || !MoonBridge.rustAutoBitrateFeedbackSetLocalLan(next, localLan)) return false;
            System.arraycopy(next, 0, feedbackState, 0, next.length);
            holdQuality = hold;
            tuningMode = mode;
            return true;
        }

        public String getRoute() { return route; }
        public int getDownstreamEstimateKbps() { return downstreamEstimateKbps; }

        public int getHistoricalVideoKbps() {
            throughputHistory.prune(android.os.SystemClock.elapsedRealtime());
            return throughputHistory.lowerQuartileKbps();
        }

        public boolean hasHistoricalVideoThroughput() {
            throughputHistory.prune(android.os.SystemClock.elapsedRealtime());
            return throughputHistory.size() >= 3;
        }

        public void recordThroughputSample(int receivedKbps, long nowMs) {
            throughputHistory.add(nowMs, receivedKbps);
        }

        public synchronized int nextEncoderTarget(int applied, int received, int lost, int frames, int rttMs, long nowMs) {
            // Single source of truth in Rust (`android_auto_bitrate.rs`), which now handles
            // sustained severe loss during hold-quality and non-VPN queue delay directly.
            return MoonBridge.rustAutoBitrateFeedbackStep(feedbackState, applied, received, lost, frames, rttMs, nowMs);
        }
    }

    /**
     * @deprecated Sustained severe loss and non-VPN bufferbloat handling now live inside
     * Rust `android_auto_bitrate.rs`. Retained only for existing unit test compatibility.
     */
    @Deprecated
    static final class CongestionGuard {
        private static final long SAMPLE_GAP_RESET_MS = 2_500L;
        private static final long COOLDOWN_MS = 4_000L;

        private final boolean holdQuality;
        private final boolean watchNonVpnDelay;
        private final boolean localLan;
        private final int ceilingKbps;

        private long lastSampleMs = -1L;
        private long nextChangeMs = 0L;
        private int sustainedLossWindows = 0;
        private int severeLossWindows = 0;
        private double baselineRtt = 0.0;
        private int rttSamples = 0;
        private int previousRtt = 0;
        private int olderRtt = 0;
        private int delayedWindows = 0;
        private int clearWindows = 0;
        private boolean delayReductionApplied = false;

        CongestionGuard(boolean holdQuality, boolean watchNonVpnDelay, boolean localLan, int ceilingKbps) {
            this.holdQuality = holdQuality;
            this.watchNonVpnDelay = watchNonVpnDelay;
            this.localLan = localLan;
            this.ceilingKbps = ceilingKbps;
        }

        int reconcile(int rustTarget, int applied, int received, int lost, int frames, int rttMs, long nowMs) {
            if (applied <= 0) {
                return rustTarget;
            }
            if (lastSampleMs >= 0L && nowMs - lastSampleMs > SAMPLE_GAP_RESET_MS) {
                sustainedLossWindows = 0;
                severeLossWindows = 0;
                delayedWindows = 0;
                clearWindows = 0;
            }
            lastSampleMs = nowMs;

            boolean severeStall = frames >= 2 && received == 0 && lost >= 2 && lost * 10 >= frames;
            boolean validWindow = !((frames < 8 && !severeStall)
                    || lost < 0
                    || lost > frames
                    || (received <= 0 && !severeStall));
            if (!validWindow) {
                sustainedLossWindows = 0;
                severeLossWindows = 0;
                delayedWindows = 0;
                clearWindows = 0;
                return rustTarget;
            }

            float loss = (float) lost / (float) frames;
            boolean carryingVideo = received >= applied * 0.55f;
            boolean elevatedRtt = observeRttDelay(rttMs, carryingVideo);

            if (loss >= 0.15f) {
                severeLossWindows++;
            } else {
                severeLossWindows = 0;
            }
            if (loss >= 0.05f) {
                sustainedLossWindows++;
            } else {
                sustainedLossWindows = 0;
            }

            if (rustTarget > 0) {
                // Do not let native recovery ramp up into active non-VPN bufferbloat.
                if (rustTarget > applied && elevatedRtt) {
                    return 0;
                }
                nextChangeMs = nowMs + COOLDOWN_MS;
                sustainedLossWindows = 0;
                severeLossWindows = 0;
                if (elevatedRtt && rustTarget < applied) {
                    delayReductionApplied = true;
                }
                return rustTarget;
            }

            if (nowMs < nextChangeMs) {
                return 0;
            }

            boolean lowRttLan = localLan && rttMs >= 0 && rttMs < 40 && !elevatedRtt && !severeStall;
            int minFloor = lowRttLan
                    ? (ceilingKbps >= 45_000 ? 16_000
                    : ceilingKbps >= 20_000 ? 12_000
                    : ceilingKbps >= 12_000 ? 8_000 : 750)
                    : 750;
            int effectiveCeiling = ceilingKbps > 0 ? ceilingKbps : applied;
            int floor = Math.min(minFloor, Math.min(effectiveCeiling, applied));

            int target = 0;
            if (holdQuality && (severeStall || severeLossWindows >= 2)) {
                int retainPct = lowRttLan ? 80 : 65;
                target = Math.max(floor, (int) ((long) applied * retainPct / 100L));
                if (elevatedRtt) {
                    delayReductionApplied = true;
                }
            } else if (holdQuality && sustainedLossWindows >= 3) {
                int retainPct = lowRttLan ? 85 : 80;
                target = Math.max(floor, (int) ((long) applied * retainPct / 100L));
                if (elevatedRtt) {
                    delayReductionApplied = true;
                }
            } else if (watchNonVpnDelay && delayedWindows >= 3 && !delayReductionApplied) {
                target = Math.max(floor, (int) ((long) applied * 80L / 100L));
                delayReductionApplied = true;
            }

            if (target <= 0 || target >= applied) {
                return 0;
            }
            nextChangeMs = nowMs + COOLDOWN_MS;
            sustainedLossWindows = 0;
            severeLossWindows = 0;
            return target;
        }

        private boolean observeRttDelay(int rttMs, boolean carryingVideo) {
            if (!watchNonVpnDelay || rttMs <= 0) {
                delayedWindows = 0;
                clearWindows = 0;
                return false;
            }
            boolean elevated = rttSamples >= 3
                    && rttMs > baselineRtt + Math.max(30.0, baselineRtt * 0.6);
            if (rttSamples >= 2) {
                int middle = Math.max(
                        Math.min(olderRtt, previousRtt),
                        Math.min(rttMs, Math.max(olderRtt, previousRtt)));
                if (baselineRtt == 0.0 || middle < baselineRtt) {
                    baselineRtt = middle;
                } else {
                    baselineRtt += Math.min((middle - baselineRtt) * 0.04, 1.0);
                }
            }
            olderRtt = previousRtt;
            previousRtt = rttMs;
            if (rttSamples < 3) {
                rttSamples++;
            }
            if (elevated && carryingVideo) {
                delayedWindows++;
            } else {
                delayedWindows = 0;
            }
            if (elevated) {
                clearWindows = 0;
            } else {
                clearWindows++;
                if (clearWindows >= 3) {
                    delayReductionApplied = false;
                }
            }
            return elevated;
        }
    }
}
