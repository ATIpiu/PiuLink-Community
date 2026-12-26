package com.limelight.piulink;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.content.Intent;
import android.content.SharedPreferences;
import android.os.Build;
import android.preference.PreferenceManager;
import android.view.View;
import android.view.ViewGroup;
import android.webkit.JavascriptInterface;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.Toast;

import androidx.core.graphics.Insets;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;

import com.journeyapps.barcodescanner.ScanOptions;
import com.limelight.BuildConfig;
import com.limelight.AppView;
import com.limelight.HudPreferences;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.PlatformBinding;
import com.limelight.computers.ComputerManagerService;
import com.limelight.computers.ConnectionHistory;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.preferences.AddComputerManually;
import com.limelight.preferences.AutoUnlockDialog;
import com.limelight.preferences.LogActivity;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamSettings;
import com.limelight.preferences.UnlockCredentialStore;
import com.limelight.preferences.UpdateActivity;
import com.limelight.utils.NetHelper;
import com.limelight.utils.ServerHelper;
import com.limelight.utils.TailscaleLauncher;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.security.cert.X509Certificate;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * Full-screen Matte Glass WebView controller for touchscreen phone/tablet home UI.
 */
public final class MatteHomeController {
    public static final String ASSET_URL = "file:///android_asset/matte_ui/index.html";
    private static final String PREF_TRANSPARENT = "matte_transparent";
    private static final String PREF_REDUCED_MOTION = "matte_reduced_motion";
    private static final String PREF_DISPLAY_THEME = "display_theme";
    private static final String PREF_SKIPPED_UPDATE_VERSION = "skipped_update_version";
    private static final String PREF_ANNOUNCEMENTS = "official_announcements";
    private static final String PREF_DISMISSED_ANNOUNCEMENTS = "dismissed_items";
    private static final String[] ANNOUNCEMENT_URLS = new String[]{
            "https://atipiu.github.io/PiuLink-Community/announcements.json",
            "https://blog.atipiu.org/piulink/announcements.json"
    };
    private static final int ANNOUNCEMENT_BYTE_LIMIT = 16_384;
    private static final int BG_COLOR_LIGHT = 0xFFF5F7FB;
    private static final int BG_COLOR_DARK = 0xFF0E1420;

    public interface Callbacks {
        ComputerDetails findComputer(String uuid);
        ComputerManagerService.ComputerManagerBinder getManagerBinder();
        void connectDesktop(ComputerDetails pc, boolean invitationOnly);
        void cancelConnect();
        void scanQr(Intent scanIntent);
        void addManual(String raw);
        void refreshDiscovery();
        void openHistory();
        void openDeviceRoutes(ComputerDetails pc);
        void wakeComputer(ComputerDetails pc);
        void openSsh(ComputerDetails pc);
        void sendFile(ComputerDetails pc);
        void openAssistant(ComputerDetails pc);
        void quitRunningApp(ComputerDetails pc, int expectedAppId);
        void removeComputer(ComputerDetails pc);
        void openAppList(ComputerDetails pc, boolean showHidden);
        void cancelPairing();
        void submitAccessPassword(String password);
        void requestOwnerApproval();
        void onClientCertRejected(ComputerDetails pc);
        void onComputersSynced();
    }

    private final Activity activity;
    private final Callbacks callbacks;
    private final WebView webView;
    private final ExecutorService appsExecutor = Executors.newFixedThreadPool(2, r -> {
        Thread t = new Thread(r, "PiuLink-MatteApps");
        t.setDaemon(true);
        return t;
    });

    private boolean pageLoaded;
    private final java.util.List<String> pendingJsScripts = new java.util.ArrayList<>();
    private final Object announcementLock = new Object();
    private float lastTopDp = 24f;
    private float lastBottomDp = 16f;
    private float lastImeDp = 0f;
    private String lastComputersJson = "[]";
    private boolean connectingActive;
    private String connectingText = "";
    private String connectingUuid = "";
    private String activePairingJson;
    private volatile boolean noticesInFlight;
    private long lastNoticesFetchMs;
    private static final boolean PHONE_HOST_BRIDGE_ENABLED = true;
    private volatile String lastAnnouncementsJson = "[]";
    private volatile String lastUpdateJson = "null";
    private final com.limelight.piulink.host.PhoneHostService.StatusListener phoneHostListener = snapshot -> pushPhoneHostState(snapshot);

    @SuppressLint("SetJavaScriptEnabled")
    public MatteHomeController(Activity activity, Callbacks callbacks) {
        this.activity = activity;
        this.callbacks = callbacks;
        this.webView = new WebView(activity);
        this.webView.setLayoutParams(new ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT));
        boolean initialDark = com.limelight.utils.UiHelper.isDarkThemeResolved(activity);
        this.webView.setBackgroundColor(initialDark ? BG_COLOR_DARK : BG_COLOR_LIGHT);
        applySystemBars(initialDark);
        this.webView.setOverScrollMode(View.OVER_SCROLL_NEVER);
        this.webView.setVerticalScrollBarEnabled(false);
        this.webView.setHorizontalScrollBarEnabled(false);

        WebSettings settings = this.webView.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setDomStorageEnabled(true);
        settings.setAllowFileAccess(false);
        settings.setAllowContentAccess(false);
        settings.setAllowFileAccessFromFileURLs(false);
        settings.setAllowUniversalAccessFromFileURLs(false);
        settings.setSupportZoom(false);
        settings.setBuiltInZoomControls(false);
        settings.setDisplayZoomControls(false);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
            settings.setMixedContentMode(WebSettings.MIXED_CONTENT_NEVER_ALLOW);
        }

        this.webView.addJavascriptInterface(new NativeBridge(), "PiuLinkNative");
        this.webView.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
                String url = request != null && request.getUrl() != null ? request.getUrl().toString() : "";
                return !ASSET_URL.equals(url);
            }

            @Override
            public boolean shouldOverrideUrlLoading(WebView view, String url) {
                return !ASSET_URL.equals(url);
            }

            @Override
            public void onPageFinished(WebView view, String url) {
                pageLoaded = true;
                pushInsets(lastTopDp, lastBottomDp, lastImeDp);
                pushComputers(lastComputersJson);
                if (connectingActive) {
                    pushConnectingState(true, connectingText, connectingUuid);
                }
                if (activePairingJson != null) {
                    pushPairingEvent(activePairingJson);
                }
                pushAnnouncements(lastAnnouncementsJson);
                pushUpdateAvailable(lastUpdateJson);
                refreshNoticesAsync(false);
                if (PHONE_HOST_BRIDGE_ENABLED) {
                    com.limelight.piulink.host.PhoneHostService.addStatusListener(phoneHostListener);
                    pushPhoneHostState(com.limelight.piulink.host.PhoneHostService.getLatestSnapshot());
                }
                java.util.List<String> queued;
                synchronized (pendingJsScripts) {
                    queued = new java.util.ArrayList<>(pendingJsScripts);
                    pendingJsScripts.clear();
                }
                for (String script : queued) {
                    evalJs(script);
                }
            }
        });

        attachInsets();
        this.webView.loadUrl(ASSET_URL);
    }

    static JSONArray launcherItems(List<NvApp> apps, java.util.Set<Integer> hidden) throws org.json.JSONException {
        JSONArray items = new JSONArray();
        NvApp desktop = AppView.findPublishedDesktop(apps, hidden);
        for (NvApp app : apps) {
            if (app.getAppId() <= 0 || hidden.contains(app.getAppId())) continue;
            JSONObject entry = new JSONObject();
            entry.put("id", app.getAppId());
            entry.put("name", app.getAppName());
            entry.put("hdr", app.isHdrSupported());
            entry.put("desktop", app == desktop);
            items.put(entry);
        }
        return items;
    }

    public WebView getWebView() {
        return webView;
    }

    public boolean isPageLoaded() {
        return pageLoaded;
    }

    public void attachInsets() {
        ViewCompat.setOnApplyWindowInsetsListener(webView, (v, windowInsets) -> {
            Insets bars = windowInsets.getInsets(
                    WindowInsetsCompat.Type.systemBars() | WindowInsetsCompat.Type.displayCutout());
            Insets ime = windowInsets.getInsets(WindowInsetsCompat.Type.ime());
            float density = activity.getResources().getDisplayMetrics().density;
            if (density <= 0f) density = 1f;
            lastTopDp = bars.top / density;
            lastBottomDp = bars.bottom / density;
            lastImeDp = ime.bottom / density;
            pushInsets(lastTopDp, lastBottomDp, lastImeDp);
            return WindowInsetsCompat.CONSUMED;
        });
        ViewCompat.requestApplyInsets(webView);
    }

    public void syncComputers(List<ComputerDetails> computers) {
        JSONArray array = new JSONArray();
        if (computers != null) {
            for (ComputerDetails details : computers) {
                if (details == null || details.uuid == null) continue;
                try {
                    JSONObject item = new JSONObject();
                    item.put("uuid", details.uuid);
                    item.put("name", details.name != null ? details.name : "");
                    item.put("remark", DeviceRemarks.get(activity, details.uuid));
                    item.put("online", details.state == ComputerDetails.State.ONLINE);
                    item.put("paired", details.pairState == PairingManager.PairState.PAIRED);
                    item.put("hasCert", details.serverCert != null);
                    item.put("state", details.state != null ? details.state.name() : "UNKNOWN");
                    item.put("runningGameId", details.runningGameId);
                    item.put("activeAddress", details.activeAddress != null ? details.activeAddress.toString() : "");
                    item.put("hasInvite", ConnectionHistory.hasAcceptedInvite(activity, details.uuid));
                    item.put("lastUsed", ConnectionHistory.latestUsedMs(activity, details.uuid));
                    item.put("hasAutoUnlock", details.serverCert != null
                            && UnlockCredentialStore.has(activity, details.uuid, details.serverCert));
                    array.put(item);
                } catch (JSONException e) {
                    LimeLog.warning("MatteHomeController.syncComputers JSON error: " + e.getMessage());
                }
            }
        }
        lastComputersJson = array.toString();
        pushComputers(lastComputersJson);
    }

    private void pushPhoneHostState(com.limelight.piulink.host.PhoneHostService.HostSnapshot snap) {
        if (!PHONE_HOST_BRIDGE_ENABLED) {
            return;
        }
        try {
            JSONObject obj = new JSONObject();
            boolean running = snap != null && snap.running;
            obj.put("running", running);
            obj.put("activeSession", snap != null && snap.streaming);
            String localIp = "";
            String accessPassword = "";
            String pendingApproval = "";
            int pairedCount = 0;
            if (running && com.limelight.piulink.host.HostNativeBridge.isLoaded()) {
                try {
                    JSONObject st = new JSONObject(com.limelight.piulink.host.HostNativeBridge.status());
                    localIp = st.optString("local_ip", "");
                    accessPassword = st.optString("access_password", "");
                    pendingApproval = st.isNull("pending_approval_client") ? "" : st.optString("pending_approval_client", "");
                    pairedCount = st.optInt("paired_count", 0);
                } catch (JSONException e) {
                    LimeLog.warning("MatteHomeController.pushPhoneHostState status JSON error: " + e.getMessage());
                }
            }
            obj.put("localIp", localIp);
            obj.put("accessPassword", accessPassword);
            obj.put("pendingApprovalClient", pendingApproval);
            obj.put("httpPort", snap != null && snap.basePort > 0 ? snap.basePort : com.limelight.piulink.host.PhoneHostService.getSavedBasePort(activity));
            obj.put("pendingPinClient", snap != null && snap.pinRequested ? (snap.pinClientInfo != null ? snap.pinClientInfo : "新设备") : "");
            obj.put("pairedCount", pairedCount);
            obj.put("hasProjection", snap != null && snap.hasProjection);
            obj.put("accessibilityEnabled", com.limelight.piulink.host.PiuLinkHostInputService.isServiceEnabled(activity));
            boolean inviteEnabled = snap != null && snap.inviteActive;
            String inviteCode = snap != null && snap.inviteCode != null ? snap.inviteCode : "";
            if (!inviteEnabled && com.limelight.piulink.host.HostNativeBridge.isLoaded()) {
                try {
                    JSONObject inv = new JSONObject(com.limelight.piulink.host.HostNativeBridge.updateInvite("status", ""));
                    inviteEnabled = inv.optBoolean("enabled", false);
                    inviteCode = inv.optString("inviteCode", "");
                } catch (JSONException e) {
                    LimeLog.warning("MatteHomeController.pushPhoneHostState invite JSON error: " + e.getMessage());
                }
            }
            obj.put("inviteEnabled", inviteEnabled);
            obj.put("inviteCode", inviteCode);
            evalJs("if(window.onPhoneHostState)window.onPhoneHostState(" + jsQuote(obj.toString()) + ");");
        } catch (JSONException e) {
            LimeLog.warning("MatteHomeController.pushPhoneHostState build JSON error: " + e.getMessage());
        }
    }

    public void setConnectingState(boolean active, String text, String uuid) {
        connectingActive = active;
        connectingText = text != null ? text : "";
        connectingUuid = uuid != null ? uuid : "";
        pushConnectingState(connectingActive, connectingText, connectingUuid);
    }

    public String getConnectingUuid() {
        return connectingUuid;
    }

    public void showAccessPrompt(String hostName, String fingerprint, String error, String expectedUuid,
                                 boolean waitingHost, boolean passwordBusy, boolean clearPassword) {
        try {
            JSONObject obj = new JSONObject();
            obj.put("mode", "access");
            obj.put("hostName", hostName != null ? hostName : "");
            obj.put("fingerprint", fingerprint != null ? fingerprint : "");
            obj.put("error", error != null ? error : "");
            obj.put("expectedUuid", expectedUuid != null ? expectedUuid : "");
            obj.put("waitingHost", waitingHost);
            obj.put("busy", passwordBusy);
            obj.put("clearPassword", clearPassword);
            activePairingJson = obj.toString();
            pushPairingEvent(activePairingJson);
        } catch (JSONException ignored) {
        }
    }

    public void dismissPairing() {
        activePairingJson = null;
        try {
            JSONObject obj = new JSONObject();
            obj.put("type", "dismiss");
            pushPairingEvent(obj.toString());
        } catch (JSONException ignored) {
        }
    }

    public void showToast(String message) {
        if (message == null || message.isEmpty()) return;
        runOnUi(() -> {
            if (pageLoaded) {
                evalJs("if(window.onToast)window.onToast(" + jsQuote(message) + ");");
            } else {
                Toast.makeText(activity, message, Toast.LENGTH_SHORT).show();
            }
        });
    }

    public void reloadSettings() {
        runOnUi(() -> {
            if (pageLoaded) {
                evalJs("if(typeof loadSettingsFromNative==='function'){loadSettingsFromNative();if(state.modal)renderModal();}");
            }
        });
    }

    public void onBackPressed(Runnable fallback) {
        runOnUi(() -> {
            if (!pageLoaded) {
                fallback.run();
                return;
            }
            webView.evaluateJavascript("Boolean(window.onAndroidBack && window.onAndroidBack())", value -> {
                if (!"true".equals(value)) {
                    fallback.run();
                }
            });
        });
    }

    public void destroy() {
        com.limelight.piulink.host.PhoneHostService.removeStatusListener(phoneHostListener);
        pageLoaded = false;
        appsExecutor.shutdownNow();
        ViewGroup parent = webView.getParent() instanceof ViewGroup ? (ViewGroup) webView.getParent() : null;
        if (parent != null) {
            parent.removeView(webView);
        }
        webView.removeJavascriptInterface("PiuLinkNative");
        webView.stopLoading();
        webView.destroy();
    }

    private static String jsQuote(String value) {
        return JSONObject.quote(value != null ? value : "")
                .replace("\u2028", "\\u2028")
                .replace("\u2029", "\\u2029");
    }

    private void applySystemBars(boolean isDark) {
        android.view.Window window = activity.getWindow();
        if (window == null) return;
        androidx.core.view.WindowInsetsControllerCompat controller =
                androidx.core.view.WindowCompat.getInsetsController(window, window.getDecorView());
        if (controller != null) {
            controller.setAppearanceLightStatusBars(!isDark);
            controller.setAppearanceLightNavigationBars(!isDark);
        }
    }

    private void pushInsets(float topDp, float bottomDp, float imeDp) {
        runOnUi(() -> {
            if (pageLoaded) {
                evalJs("if(window.onInsetsChanged)window.onInsetsChanged("
                        + topDp + "," + bottomDp + "," + imeDp + ");");
            }
        });
    }

    private void pushComputers(String json) {
        runOnUi(() -> {
            if (pageLoaded) {
                evalJs("if(window.onComputersUpdated)window.onComputersUpdated(" + jsQuote(json) + ");");
            }
        });
    }

    private void pushConnectingState(boolean active, String text, String uuid) {
        runOnUi(() -> {
            if (pageLoaded) {
                evalJs("if(window.onConnectingState)window.onConnectingState("
                        + active + "," + jsQuote(text) + "," + jsQuote(uuid) + ");");
            }
        });
    }

    private void pushPairingEvent(String json) {
        runOnUi(() -> {
            if (pageLoaded) {
                evalJs("if(window.onPairingEvent)window.onPairingEvent(" + jsQuote(json) + ");");
            }
        });
    }

    private void pushAnnouncements(String json) {
        runOnUi(() -> {
            String fresh = filterCachedAnnouncementsJson(json);
            lastAnnouncementsJson = fresh;
            if (pageLoaded) {
                evalJs("if(window.onAnnouncementsUpdated)window.onAnnouncementsUpdated(" + jsQuote(fresh) + ");");
            }
        });
    }

    private void pushUpdateAvailable(String json) {
        runOnUi(() -> {
            String fresh = filterUpdatePayloadJson(json);
            lastUpdateJson = fresh;
            if (pageLoaded) {
                evalJs("if(window.onUpdateAvailable)window.onUpdateAvailable(" + jsQuote(fresh) + ");");
            }
        });
    }

    private String filterAnnouncementsJson(String rawBody) {
        try {
            List<Announcements.Item> items = Announcements.readItems(
                    new JSONObject(rawBody),
                    com.limelight.utils.UiHelper.currentLocale(activity));
            if (items == null) return null;
            SharedPreferences prefs = activity.getSharedPreferences(PREF_ANNOUNCEMENTS, android.content.Context.MODE_PRIVATE);
            java.util.Set<String> dismissed = prefs.getStringSet(PREF_DISMISSED_ANNOUNCEMENTS, java.util.Collections.emptySet());
            JSONArray out = new JSONArray();
            for (Announcements.Item item : items) {
                // Share the exact digest format computed by Announcements.Item so dismissals
                // stay in sync between native Announcements view and Matte Home WebView.
                String id = item.key;
                if (dismissed != null && dismissed.contains(id)) {
                    continue;
                }
                JSONObject row = new JSONObject();
                row.put("id", id);
                row.put("title", item.title);
                row.put("body", item.body);
                out.put(row);
            }
            return out.toString();
        } catch (JSONException e) {
            LimeLog.warning("MatteHomeController.filterAnnouncementsJson error: " + e.getMessage());
            return null;
        }
    }

    private String filterCachedAnnouncementsJson(String json) {
        if (json == null || json.trim().isEmpty()) return "[]";
        try {
            SharedPreferences prefs = activity.getSharedPreferences(PREF_ANNOUNCEMENTS, android.content.Context.MODE_PRIVATE);
            java.util.Set<String> dismissed = prefs.getStringSet(PREF_DISMISSED_ANNOUNCEMENTS, java.util.Collections.emptySet());
            JSONArray arr = new JSONArray(json);
            JSONArray filtered = new JSONArray();
            for (int i = 0; i < arr.length(); i++) {
                JSONObject item = arr.optJSONObject(i);
                if (item == null) continue;
                String id = item.optString("id", "").trim();
                if (dismissed != null && !id.isEmpty() && dismissed.contains(id)) {
                    continue;
                }
                filtered.put(item);
            }
            return filtered.toString();
        } catch (JSONException e) {
            LimeLog.warning("MatteHomeController.filterCachedAnnouncementsJson error: " + e.getMessage());
            return "[]";
        }
    }

    private String filterUpdatePayloadJson(String json) {
        if (json == null || "null".equals(json) || json.trim().isEmpty()) return "null";
        try {
            JSONObject payload = new JSONObject(json);
            String version = payload.optString("version", "").trim();
            if (version.isEmpty()) return "null";
            SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(activity);
            String skipped = prefs.getString(PREF_SKIPPED_UPDATE_VERSION, "").trim();
            if (version.equalsIgnoreCase(skipped)) {
                return "null";
            }
            return payload.toString();
        } catch (JSONException e) {
            LimeLog.warning("MatteHomeController.filterUpdatePayloadJson error: " + e.getMessage());
            return "null";
        }
    }

    private void refreshNoticesAsync(boolean force) {
        long now = android.os.SystemClock.elapsedRealtime();
        if (noticesInFlight || (!force && lastNoticesFetchMs > 0 && now - lastNoticesFetchMs < 60_000L)) {
            return;
        }
        noticesInFlight = true;
        lastNoticesFetchMs = now;
        // Run signed update check independently so slow/blocked announcement feeds
        // never stall or delay update detection.
        appsExecutor.execute(() -> {
            try {
                com.limelight.preferences.AndroidUpdateChecker.ReleaseInfo release =
                        com.limelight.preferences.AndroidUpdateChecker.check(
                                BuildConfig.UPDATE_CHANNEL, BuildConfig.VERSION_NAME);
                String updatePayloadJson = "null";
                if (release != null) {
                    String latestVer = release.version;
                    SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(activity);
                    String skipped = prefs.getString(PREF_SKIPPED_UPDATE_VERSION, "").trim();
                    if (!latestVer.isEmpty() && !latestVer.equalsIgnoreCase(skipped)) {
                        JSONObject payload = new JSONObject();
                        payload.put("version", latestVer);
                        payload.put("currentVersion", BuildConfig.VERSION_NAME);
                        payload.put("channel", BuildConfig.UPDATE_CHANNEL);
                        payload.put("url", release.url != null ? release.url : "");
                        updatePayloadJson = payload.toString();
                    }
                }
                pushUpdateAvailable(updatePayloadJson);
            } catch (Exception err) {
                // Allow a subsequent refresh attempt if this update check failed transiently.
                lastNoticesFetchMs = 0;
                LimeLog.warning("MatteHome update check failed: " + err.getMessage());
            }
        });
        appsExecutor.execute(() -> {
            try {
                // Official announcements (GitHub Pages primary, VPS fallback)
                for (String feedUrl : ANNOUNCEMENT_URLS) {
                    try {
                        JSONObject rpc = new JSONObject();
                        rpc.put("url", feedUrl);
                        rpc.put("method", "GET");
                        rpc.put("timeoutMs", 5000);
                        rpc.put("followRedirects", false);
                        String raw = PiuLinkRustBridge.invoke("publicHttpsRequest", rpc.toString());
                        JSONObject resp = new JSONObject(raw);
                        if (!resp.optBoolean("ok", false)) continue;
                        JSONObject data = resp.optJSONObject("data");
                        int code = data != null ? data.optInt("status", 0) : 0;
                        String body = data != null ? data.optString("body", "") : "";
                        if (code >= 200 && code < 300 && !body.isEmpty() && body.length() <= ANNOUNCEMENT_BYTE_LIMIT) {
                            String filtered = filterAnnouncementsJson(body);
                            if (filtered != null) {
                                pushAnnouncements(filtered);
                                break;
                            }
                        }
                    } catch (Exception err) {
                        LimeLog.warning("MatteHome announcements fetch failed: " + err.getMessage());
                    }
                }
            } finally {
                noticesInFlight = false;
            }
        });
    }

    private void evalJs(String script) {
        if (activity.isFinishing() || activity.isDestroyed() || script == null) return;
        if (!pageLoaded) {
            synchronized (pendingJsScripts) {
                if (pendingJsScripts.size() < 64) {
                    pendingJsScripts.add(script);
                }
            }
            return;
        }
        webView.evaluateJavascript(script, null);
    }

    private void runOnUi(Runnable action) {
        if (activity.isFinishing() || activity.isDestroyed()) return;
        activity.runOnUiThread(() -> {
            if (!activity.isFinishing() && !activity.isDestroyed()) {
                action.run();
            }
        });
    }

    private final class NativeBridge {
        @JavascriptInterface
        public void connectDesktop(String uuid, boolean invitationOnly) {
            runOnUi(() -> {
                ComputerDetails pc = callbacks.findComputer(uuid);
                if (pc == null) {
                    showToast(activity.getString(R.string.error_pc_offline));
                    return;
                }
                callbacks.connectDesktop(pc, invitationOnly);
            });
        }

        @JavascriptInterface
        public void cancelConnect() {
            runOnUi(() -> {
                callbacks.cancelConnect();
                setConnectingState(false, "", "");
            });
        }

        @JavascriptInterface
        public void scanQr() {
            runOnUi(() -> {
                Intent scanIntent = new ScanOptions()
                        .setDesiredBarcodeFormats("QR_CODE")
                        .setCaptureActivity(InviteScanActivity.class)
                        .setOrientationLocked(false)
                        .setBeepEnabled(false)
                        .setBarcodeImageEnabled(false)
                        .createScanIntent(activity);
                callbacks.scanQr(scanIntent);
            });
        }

        @JavascriptInterface
        public void addManual(String raw) {
            runOnUi(() -> callbacks.addManual(raw != null ? raw : ""));
        }

        @JavascriptInterface
        public void refreshDiscovery() {
            runOnUi(callbacks::refreshDiscovery);
        }

        @JavascriptInterface
        public void openHistory() {
            runOnUi(callbacks::openHistory);
        }

        @JavascriptInterface
        public void openDeviceRoutes(String uuid) {
            runOnUi(() -> {
                ComputerDetails pc = callbacks.findComputer(uuid);
                if (pc != null) {
                    callbacks.openDeviceRoutes(pc);
                }
            });
        }

        @JavascriptInterface
        public void openTailscale() {
            runOnUi(() -> TailscaleLauncher.openAppOrPlayStore(activity));
        }

        @JavascriptInterface
        public void openSetupWizard() {
            runOnUi(() -> {
                activity.startActivity(new Intent(activity, SetupActivity.class));
                PiuLinkTransitions.applyForward(activity);
            });
        }

        @JavascriptInterface
        public void openExternalUrl(String url) {
            final String target = url != null ? url.trim() : null;
            if (target == null || !target.startsWith("https://")) {
                return;
            }
            runOnUi(() -> {
                try {
                    activity.startActivity(new Intent(Intent.ACTION_VIEW, android.net.Uri.parse(target))
                            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
                } catch (Exception e) {
                    LimeLog.warning("MatteHomeController.openExternalUrl failed: " + e.getMessage());
                    showToast("无法打开外部链接");
                }
            });
        }

        @JavascriptInterface
        public void setRemark(String uuid, String remark) {
            runOnUi(() -> {
                if (uuid == null || uuid.isEmpty()) return;
                DeviceRemarks.set(activity, uuid, remark != null ? remark : "");
                callbacks.onComputersSynced();
            });
        }

        @JavascriptInterface
        public void saveAutoUnlock(String uuid, String credential) {
            runOnUi(() -> {
                ComputerDetails pc = callbacks.findComputer(uuid);
                if (pc == null || pc.serverCert == null) {
                    showToast(activity.getString(R.string.pcview_auto_unlock_save_failed));
                    return;
                }
                if (!UnlockCredentialStore.isValidCredential(credential)) {
                    showToast(activity.getString(R.string.pcview_auto_unlock_hint_empty));
                    return;
                }
                boolean ok = UnlockCredentialStore.save(activity, pc.uuid, pc.serverCert, credential);
                showToast(activity.getString(ok
                        ? R.string.pcview_auto_unlock_saved
                        : R.string.pcview_auto_unlock_save_failed));
                if (ok) {
                    callbacks.onComputersSynced();
                    reloadSettings();
                }
            });
        }

        @JavascriptInterface
        public void clearAutoUnlock(String uuid) {
            runOnUi(() -> {
                if (uuid == null || uuid.isEmpty()) return;
                UnlockCredentialStore.clear(activity, uuid);
                showToast(activity.getString(R.string.pcview_auto_unlock_cleared));
                callbacks.onComputersSynced();
                reloadSettings();
            });
        }

        @JavascriptInterface
        public void wakeComputer(String uuid) {
            runOnUi(() -> {
                ComputerDetails pc = callbacks.findComputer(uuid);
                if (pc != null) {
                    callbacks.wakeComputer(pc);
                }
            });
        }

        @JavascriptInterface
        public void openSsh(String uuid) {
            runOnUi(() -> {
                ComputerDetails pc = callbacks.findComputer(uuid);
                if (pc != null) {
                    callbacks.openSsh(pc);
                }
            });
        }

        @JavascriptInterface
        public void sendFile(String uuid) {
            runOnUi(() -> {
                ComputerDetails pc = callbacks.findComputer(uuid);
                if (pc != null) {
                    callbacks.sendFile(pc);
                }
            });
        }

        @JavascriptInterface
        public void openPhoneHost() {
            if (!PHONE_HOST_BRIDGE_ENABLED) {
                LimeLog.warning("MatteHomeController.openPhoneHost blocked: PhoneHost UI disabled");
                return;
            }
            runOnUi(() -> {
                Intent intent = new Intent(activity, com.limelight.piulink.host.PhoneHostActivity.class);
                activity.startActivity(intent);
            });
        }

        @JavascriptInterface
        public void togglePhoneHost(boolean enable) {
            if (!PHONE_HOST_BRIDGE_ENABLED) {
                LimeLog.warning("MatteHomeController.togglePhoneHost blocked: PhoneHost UI disabled");
                return;
            }
            runOnUi(() -> {
                if (enable) {
                    String name = com.limelight.piulink.host.PhoneHostService.getSavedDeviceName(activity);
                    int port = com.limelight.piulink.host.PhoneHostService.getSavedBasePort(activity);
                    com.limelight.piulink.host.PhoneHostProjectionActivity.launchForStart(activity, name, port);
                } else {
                    com.limelight.piulink.host.PhoneHostService.stopService(activity);
                }
            });
        }

        @JavascriptInterface
        public void copyPhoneHostAddress() {
            if (!PHONE_HOST_BRIDGE_ENABLED) {
                return;
            }
            appsExecutor.execute(() -> {
                String ip = "127.0.0.1";
                int port = com.limelight.piulink.host.PhoneHostService.getSavedBasePort(activity);
                try {
                    JSONObject st = new JSONObject(com.limelight.piulink.host.HostNativeBridge.status());
                    String sIp = st.optString("local_ip", "");
                    if (!sIp.isEmpty()) ip = sIp;
                    int sPort = st.optInt("http_port", port);
                    if (sPort > 0) port = sPort;
                } catch (Exception ignored) {
                }
                final String addr = ip + ":" + port;
                runOnUi(() -> {
                    android.content.ClipboardManager cm = (android.content.ClipboardManager)
                            activity.getSystemService(android.content.Context.CLIPBOARD_SERVICE);
                    if (cm != null) {
                        cm.setPrimaryClip(android.content.ClipData.newPlainText("PiuLink Host", addr));
                        Toast.makeText(activity, "已复制本机地址", Toast.LENGTH_SHORT).show();
                    }
                });
            });
        }

        @JavascriptInterface
        public void togglePhoneHostInvite() {
            if (!PHONE_HOST_BRIDGE_ENABLED) {
                return;
            }
            appsExecutor.execute(() -> {
                try {
                    JSONObject cur = new JSONObject(com.limelight.piulink.host.HostNativeBridge.updateInvite("status", ""));
                    String code = cur.optString("inviteCode", "");
                    if (!cur.optBoolean("enabled", false) || code.isEmpty()) {
                        JSONObject enabled = new JSONObject(com.limelight.piulink.host.HostNativeBridge.updateInvite("enable", ""));
                        code = enabled.optString("inviteCode", "");
                    }
                    final String finalCode = code;
                    runOnUi(() -> {
                        if (!finalCode.isEmpty()) {
                            android.content.ClipboardManager cm = (android.content.ClipboardManager)
                                    activity.getSystemService(android.content.Context.CLIPBOARD_SERVICE);
                            if (cm != null) {
                                cm.setPrimaryClip(android.content.ClipData.newPlainText("PiuLink Invite", finalCode));
                                Toast.makeText(activity, "已复制远程邀请链接", Toast.LENGTH_SHORT).show();
                            }
                        }
                        pushPhoneHostState(com.limelight.piulink.host.PhoneHostService.getLatestSnapshot());
                    });
                } catch (Exception ignored) {
                }
            });
        }

        @JavascriptInterface
        public void submitPhoneHostPin(String pin) {
            if (!PHONE_HOST_BRIDGE_ENABLED) {
                return;
            }
            appsExecutor.execute(() -> {
                com.limelight.piulink.host.HostNativeBridge.submitPin(pin != null ? pin.trim() : "");
                runOnUi(() -> pushPhoneHostState(com.limelight.piulink.host.PhoneHostService.getLatestSnapshot()));
            });
        }

        @JavascriptInterface
        public void cancelPhoneHostPin() {
            if (!PHONE_HOST_BRIDGE_ENABLED) {
                return;
            }
            appsExecutor.execute(() -> {
                com.limelight.piulink.host.HostNativeBridge.cancelPin();
                runOnUi(() -> pushPhoneHostState(com.limelight.piulink.host.PhoneHostService.getLatestSnapshot()));
            });
        }

        @JavascriptInterface
        public void decidePhoneHostApproval(boolean allow) {
            if (!PHONE_HOST_BRIDGE_ENABLED) {
                return;
            }
            appsExecutor.execute(() -> {
                com.limelight.piulink.host.HostNativeBridge.decideApproval(allow);
                runOnUi(() -> pushPhoneHostState(com.limelight.piulink.host.PhoneHostService.getLatestSnapshot()));
            });
        }

        @JavascriptInterface
        public void openAssistant(String uuid) {
            runOnUi(() -> {
                ComputerDetails pc = callbacks.findComputer(uuid);
                if (pc != null) {
                    callbacks.openAssistant(pc);
                }
            });
        }

        @JavascriptInterface
        public void quitRunningApp(String uuid, int expectedAppId) {
            runOnUi(() -> {
                ComputerDetails pc = callbacks.findComputer(uuid);
                if (pc != null && expectedAppId > 0) {
                    callbacks.quitRunningApp(pc, expectedAppId);
                }
            });
        }

        @JavascriptInterface
        public void removeComputer(String uuid) {
            runOnUi(() -> {
                ComputerDetails pc = callbacks.findComputer(uuid);
                if (pc != null) {
                    callbacks.removeComputer(pc);
                }
            });
        }

        @JavascriptInterface
        public void loadApps(String uuid) {
            runOnUi(() -> {
                if (appsExecutor.isShutdown()) return;
                ComputerDetails pc = callbacks.findComputer(uuid);
                ComputerManagerService.ComputerManagerBinder binder = callbacks.getManagerBinder();
                final String reqUuid = uuid != null ? uuid : "";
                final boolean hasPcAndBinder = (pc != null && binder != null);
                final boolean isOnline = hasPcAndBinder && pc.state == ComputerDetails.State.ONLINE && pc.activeAddress != null;
                final X509Certificate serverCert = hasPcAndBinder ? pc.serverCert : null;
                ComputerDetails.AddressTuple resolvedAddr = null;
                if (isOnline) {
                    try {
                        resolvedAddr = ServerHelper.getCurrentAddressFromComputer(pc);
                    } catch (java.io.IOException ignored) {
                    }
                }
                final ComputerDetails.AddressTuple currentAddr = resolvedAddr;
                final int httpsPort = hasPcAndBinder ? pc.httpsPort : 0;
                final String uniqueId = binder != null ? binder.getUniqueId() : null;
                final String pcUuid = pc != null ? pc.uuid : reqUuid;

                try {
                    appsExecutor.execute(() -> {
                        JSONObject res = new JSONObject();
                        JSONArray items = new JSONArray();
                        String error = "";
                        boolean certRejected = false;
                        try {
                            res.put("uuid", reqUuid);
                            if (!hasPcAndBinder) {
                                error = activity.getString(R.string.error_manager_not_running);
                            } else if (!isOnline || currentAddr == null) {
                                error = activity.getString(R.string.error_pc_offline);
                            } else if (serverCert == null) {
                                error = activity.getString(R.string.pair_fail);
                            } else {
                                JSONObject rpcParams = new JSONObject();
                                rpcParams.put("host", currentAddr.address);
                                rpcParams.put("httpsPort", httpsPort > 0 ? httpsPort : 47984);
                                rpcParams.put("serverCertDerB64", android.util.Base64.encodeToString(
                                        serverCert.getEncoded(), android.util.Base64.NO_WRAP));
                                String rustRaw = PiuLinkRustBridge.invoke("loadAppsDirect", rpcParams.toString());
                                JSONObject rustRes = new JSONObject(rustRaw);
                                if (rustRes.optBoolean("ok", false)) {
                                    JSONArray rustApps = rustRes.optJSONObject("data") != null
                                            ? rustRes.optJSONObject("data").optJSONArray("apps")
                                            : null;
                                    java.util.ArrayList<NvApp> apps = new java.util.ArrayList<>();
                                    if (rustApps != null) {
                                        for (int i = 0; i < rustApps.length(); i++) {
                                            JSONObject a = rustApps.optJSONObject(i);
                                            if (a == null) continue;
                                            apps.add(new NvApp(
                                                    a.optString("title", ""),
                                                    a.optInt("id", 0),
                                                    a.optBoolean("isHdrSupported", false)));
                                        }
                                    }
                                    LimeLog.info("MatteHomeController.loadApps via Rust: " + apps.size() + " apps");
                                    items = launcherItems(apps, AppView.readHiddenAppIds(activity, pcUuid));
                                } else {
                                    String rustErr = rustRes.optString("error", "Rust loadAppsDirect failed");
                                    LimeLog.warning("Rust loadAppsDirect failed, falling back: " + rustErr);
                                    NvHTTP http = new NvHTTP(currentAddr,
                                            httpsPort, uniqueId, serverCert,
                                            PlatformBinding.getCryptoProvider(activity));
                                    NetHelper.bindToDirectLocalNetwork(activity, http, currentAddr.address);
                                    List<NvApp> apps = http.getAppList();
                                    items = launcherItems(apps, AppView.readHiddenAppIds(activity, pcUuid));
                                }
                            }
                        } catch (Exception e) {
                            LimeLog.warning("MatteHomeController.loadApps failed: " + e.getMessage());
                            if (NvHTTP.isClientCertRejected(e)) {
                                certRejected = true;
                                error = activity.getString(R.string.pair_cert_rejected);
                                com.limelight.utils.CacheHelper.deleteCacheFile(activity.getCacheDir(), "applist", pcUuid);
                                com.limelight.piulink.access.DeviceAccessFlow.clearPermit(pcUuid);
                            } else {
                                error = e.getLocalizedMessage() != null && !e.getLocalizedMessage().isEmpty()
                                        ? e.getLocalizedMessage()
                                        : e.getClass().getSimpleName();
                            }
                        }
                        try {
                            res.put("items", items);
                            res.put("error", error);
                        } catch (JSONException e) {
                            LimeLog.warning("MatteHomeController.loadApps response JSON error: " + e.getMessage());
                        }
                        final String payload = res.toString();
                        final boolean shouldTriggerRepair = certRejected && pc != null;
                        runOnUi(() -> {
                            evalJs("if(window.onAppsLoaded)window.onAppsLoaded(" + jsQuote(payload) + ");");
                            if (shouldTriggerRepair) {
                                callbacks.onClientCertRejected(pc);
                            }
                        });
                    });
                } catch (java.util.concurrent.RejectedExecutionException rej) {
                    LimeLog.warning("MatteHomeController.loadApps executor rejected: " + rej.getMessage());
                    try {
                        JSONObject errObj = new JSONObject();
                        errObj.put("uuid", reqUuid);
                        errObj.put("items", new JSONArray());
                        errObj.put("error", activity.getString(R.string.error_manager_not_running));
                        final String payload = errObj.toString();
                        evalJs("if(window.onAppsLoaded)window.onAppsLoaded(" + jsQuote(payload) + ");");
                    } catch (JSONException ignored) {
                    }
                }
            });
        }

        @JavascriptInterface
        public void launchApp(String uuid, int appId, String appName, boolean hdr) {
            runOnUi(() -> {
                ComputerDetails pc = callbacks.findComputer(uuid);
                ComputerManagerService.ComputerManagerBinder binder = callbacks.getManagerBinder();
                if (pc == null || binder == null) {
                    showToast(activity.getString(R.string.error_manager_not_running));
                    return;
                }
                ServerHelper.doStart(activity, new NvApp(appName != null ? appName : "", appId, hdr), pc, binder);
            });
        }

        @JavascriptInterface
        public void openAppList(String uuid, boolean showHidden) {
            runOnUi(() -> {
                ComputerDetails pc = callbacks.findComputer(uuid);
                if (pc != null) {
                    callbacks.openAppList(pc, showHidden);
                }
            });
        }

        @JavascriptInterface
        public String getSettingsJson() {
            SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(activity);
            PreferenceConfiguration cfg = PreferenceConfiguration.readPreferences(activity);
            JSONObject obj = new JSONObject();
            try {
                String res = prefs.getString("list_resolution", "1920x1080");
                String fps = prefs.getString("list_fps", "60");
                int bitrate = prefs.getInt("seekbar_bitrate_kbps", 0);
                if (bitrate <= 0) bitrate = cfg.bitrate;
                obj.put("resolution", res);
                obj.put("fps", fps);
                obj.put("bitrateKbps", bitrate);
                obj.put("autoBitrate", prefs.getBoolean("checkbox_auto_bitrate", true));
                obj.put("smartDisplay", prefs.getBoolean("checkbox_smart_display", true));
                obj.put("defaultVirtualScreen", MonitorSelection.isGlobalDefaultVirtualScreen(activity));
                obj.put("trackpad", prefs.getBoolean("checkbox_touchscreen_trackpad", true));
                obj.put("absMouse", prefs.getBoolean("checkbox_absolute_mouse_mode", false));
                obj.put("localCursor", prefs.getBoolean("checkbox_local_cursor", false));
                obj.put("hostAudio", prefs.getBoolean("checkbox_host_audio", false));
                obj.put("videoFormat", prefs.getString("video_format", "auto"));
                obj.put("hdr", prefs.getBoolean("checkbox_enable_hdr", false));
                obj.put("perfOverlay", HudPreferences.isEnabled(prefs));
                obj.put("theme", prefs.getString(PREF_DISPLAY_THEME, "dark"));
                obj.put("transparent", prefs.getBoolean(PREF_TRANSPARENT, true));
                obj.put("reducedMotion", prefs.getBoolean(PREF_REDUCED_MOTION, false));
                obj.put("customPort", NvHTTP.getConfiguredCustomHttpPort(activity));
                obj.put("defaultPort", NvHTTP.DEFAULT_HTTP_PORT);
                obj.put("autoUnlockSummary", AutoUnlockDialog.summary(activity));
                obj.put("version", BuildConfig.VERSION_NAME);
            } catch (JSONException e) {
                LimeLog.warning("MatteHomeController.getSettingsJson error: " + e.getMessage());
            }
            return obj.toString();
        }

        @JavascriptInterface
        public void setPref(String key, String val) {
            if (key == null || val == null) return;
            SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(activity);
            SharedPreferences.Editor editor = prefs.edit();
            boolean displaySettingChanged = false;
            String previousDisplayRevision = PreferenceConfiguration.displaySettingsRevision(activity);
            switch (key) {
                case PREF_DISPLAY_THEME:
                    if ("light".equals(val) || "dark".equals(val) || "system".equals(val)) {
                        editor.putString(key, val);
                        editor.apply();
                        runOnUi(() -> {
                            boolean isDark = com.limelight.utils.UiHelper.isDarkThemeResolved(activity);
                            webView.setBackgroundColor(isDark ? BG_COLOR_DARK : BG_COLOR_LIGHT);
                            applySystemBars(isDark);
                        });
                    }
                    return;
                case "list_resolution": {
                    String trimmed = val.trim();
                    if (!"auto".equals(trimmed) && !"match_client".equals(trimmed)) {
                        String[] parts = trimmed.split("x", -1);
                        if (parts.length != 2) {
                            reloadSettings();
                            return;
                        }
                        try {
                            int w = Integer.parseInt(parts[0]);
                            int h = Integer.parseInt(parts[1]);
                            if (w < 320 || w > 8192 || h < 240 || h > 8192 || (w % 2) != 0 || (h % 2) != 0) {
                                showToast(activity.getString(R.string.invalid_resolution_error));
                                reloadSettings();
                                return;
                            }
                        } catch (NumberFormatException ignored) {
                            showToast(activity.getString(R.string.invalid_resolution_error));
                            reloadSettings();
                            return;
                        }
                    }
                    editor.putString(key, trimmed);
                    val = trimmed;
                    PreferenceConfiguration.noteDisplaySettingsChanged(activity);
                    displaySettingChanged = true;
                    break;
                }
                case "list_fps": {
                    String trimmed = val.trim();
                    try {
                        int fps = Integer.parseInt(trimmed);
                        if (fps < 24 || fps > 240) {
                            showToast(activity.getString(R.string.invalid_fps_error));
                            reloadSettings();
                            return;
                        }
                    } catch (NumberFormatException ignored) {
                        showToast(activity.getString(R.string.invalid_fps_error));
                        reloadSettings();
                        return;
                    }
                    editor.putString(key, trimmed);
                    val = trimmed;
                    PreferenceConfiguration.noteDisplaySettingsChanged(activity);
                    displaySettingChanged = true;
                    break;
                }
                case "video_format":
                    if (!"auto".equals(val) && !"forceav1".equals(val)
                            && !"forceh265".equals(val) && !"neverh265".equals(val)) {
                        reloadSettings();
                        return;
                    }
                    editor.putString(key, val);
                    PreferenceConfiguration.noteDisplaySettingsChanged(activity);
                    displaySettingChanged = true;
                    break;
                case "seekbar_bitrate_kbps":
                    try {
                        float parsed = Float.parseFloat(val);
                        if (!Float.isFinite(parsed) || parsed < 500f || parsed > 150000f) {
                            int clamped = Math.max(500, Math.min(150000, Math.round(Float.isFinite(parsed) ? parsed : 20000f)));
                            editor.putInt(key, clamped);
                            val = Integer.toString(clamped);
                            reloadSettings();
                        } else {
                            int kbps = Math.round(parsed);
                            editor.putInt(key, kbps);
                            val = Integer.toString(kbps);
                        }
                    } catch (NumberFormatException ignored) {
                        reloadSettings();
                        return;
                    }
                    break;
                case NvHTTP.PREF_CUSTOM_HTTP_PORT:
                    try {
                        int port = Integer.parseInt(val.trim());
                        if (port == 0) {
                            editor.remove(NvHTTP.PREF_CUSTOM_HTTP_PORT);
                        } else if (port >= NvHTTP.MIN_CUSTOM_PORT && port <= NvHTTP.MAX_CUSTOM_PORT) {
                            editor.putInt(NvHTTP.PREF_CUSTOM_HTTP_PORT, port);
                        } else {
                            showToast(activity.getString(R.string.custom_port_invalid_toast));
                            reloadSettings();
                            return;
                        }
                    } catch (NumberFormatException ignored) {
                        showToast(activity.getString(R.string.custom_port_invalid_toast));
                        reloadSettings();
                        return;
                    }
                    break;
                case "checkbox_smart_display":
                    editor.putBoolean(key, Boolean.parseBoolean(val));
                    PreferenceConfiguration.noteDisplaySettingsChanged(activity);
                    displaySettingChanged = true;
                    break;
                case "checkbox_touchscreen_trackpad": {
                    boolean enabled = Boolean.parseBoolean(val);
                    editor.putBoolean(key, enabled);
                    if (enabled) {
                        editor.putBoolean("checkbox_absolute_mouse_mode", false);
                    }
                    break;
                }
                case "checkbox_absolute_mouse_mode": {
                    boolean enabled = Boolean.parseBoolean(val);
                    editor.putBoolean(key, enabled);
                    if (enabled) {
                        editor.putBoolean("checkbox_touchscreen_trackpad", false);
                    }
                    break;
                }
                case "checkbox_auto_bitrate":
                case "checkbox_local_cursor":
                case "checkbox_host_audio":
                case "checkbox_enable_hdr":
                    editor.putBoolean(key, Boolean.parseBoolean(val));
                    break;
                case HudPreferences.KEY_ENABLE_PERF_OVERLAY:
                    HudPreferences.setEnabled(prefs, Boolean.parseBoolean(val));
                    break;
                case PREF_TRANSPARENT:
                case PREF_REDUCED_MOTION: {
                    boolean enabled = Boolean.parseBoolean(val);
                    editor.putBoolean(key, enabled);
                    final String jsClassSync = PREF_TRANSPARENT.equals(key)
                            ? "var a=document.getElementById('piulink-app');if(a)a.classList.toggle('p-solid'," + (!enabled) + ");"
                            : "var a=document.getElementById('piulink-app');if(a){a.classList.toggle('p-reduced'," + enabled + ");a.classList.toggle('pl-reduced-motion'," + enabled + ");}";
                    runOnUi(() -> evalJs(jsClassSync));
                    break;
                }
                case MonitorSelection.PREF_GLOBAL_DEFAULT_VIRTUAL_SCREEN:
                    MonitorSelection.setGlobalDefaultVirtualScreen(activity, Boolean.parseBoolean(val));
                    break;
                default:
                    return;
            }
            Object previousValue = prefs.getAll().get(key);
            editor.apply();
            if (PiuLinkRustBridge.isLibraryLoaded()) {
                try {
                    JSONObject p = new JSONObject();
                    p.put("key", key);
                    p.put("value", val);
                    JSONObject resp = new JSONObject(PiuLinkRustBridge.invoke("setPref", p.toString()));
                    if (!resp.optBoolean("ok", false)) {
                        throw new IllegalStateException(resp.optString("error", "Rust setPref failed"));
                    }
                } catch (Exception e) {
                    LimeLog.warning("MatteHomeController.setPref Rust sync failed for " + key + ": " + e.getMessage());
                    SharedPreferences.Editor revert = prefs.edit();
                    if (previousValue instanceof Boolean) revert.putBoolean(key, (Boolean) previousValue);
                    else if (previousValue instanceof Integer) revert.putInt(key, (Integer) previousValue);
                    else if (previousValue instanceof String) revert.putString(key, (String) previousValue);
                    else revert.remove(key);
                    revert.apply();
                    if (displaySettingChanged) {
                        PreferenceConfiguration.restoreDisplaySettingsRevision(activity, previousDisplayRevision);
                    }
                    reloadSettings();
                }
            }
        }

        @JavascriptInterface
        public void openFullSettings() {
            runOnUi(() -> {
                activity.startActivity(new Intent(activity, StreamSettings.class));
                PiuLinkTransitions.applyForward(activity);
            });
        }

        @JavascriptInterface
        public void openUpdates() {
            runOnUi(() -> {
                activity.startActivity(new Intent(activity, UpdateActivity.class));
                PiuLinkTransitions.applyModalEnter(activity);
            });
        }

        @JavascriptInterface
        public void openLogs() {
            runOnUi(() -> {
                activity.startActivity(new Intent(activity, LogActivity.class));
                PiuLinkTransitions.applyForward(activity);
            });
        }

        @JavascriptInterface
        public void cancelPairing() {
            runOnUi(() -> {
                activePairingJson = null;
                callbacks.cancelPairing();
            });
        }

        @JavascriptInterface
        public void submitAccessPassword(String pwd) {
            runOnUi(() -> callbacks.submitAccessPassword(pwd != null ? pwd : ""));
        }

        @JavascriptInterface
        public void syncSystemBars(boolean isDark) {
            runOnUi(() -> {
                webView.setBackgroundColor(isDark ? BG_COLOR_DARK : BG_COLOR_LIGHT);
                applySystemBars(isDark);
            });
        }

        @JavascriptInterface
        public void requestOwnerApproval() {
            runOnUi(callbacks::requestOwnerApproval);
        }

        @JavascriptInterface
        public void dismissAnnouncement(String id) {
            if (id == null || id.trim().isEmpty()) return;
            String trimmedId = id.trim();
            synchronized (announcementLock) {
                SharedPreferences prefs = activity.getSharedPreferences(PREF_ANNOUNCEMENTS, android.content.Context.MODE_PRIVATE);
                java.util.Set<String> next = new java.util.HashSet<>(
                        prefs.getStringSet(PREF_DISMISSED_ANNOUNCEMENTS, java.util.Collections.emptySet()));
                next.add(trimmedId);
                prefs.edit().putStringSet(PREF_DISMISSED_ANNOUNCEMENTS, next).apply();
            }
            String filtered = filterCachedAnnouncementsJson(lastAnnouncementsJson);
            lastAnnouncementsJson = filtered;
            pushAnnouncements(filtered);
        }

        @JavascriptInterface
        public void skipUpdateVersion(String version) {
            if (version == null || version.trim().isEmpty()) return;
            PreferenceManager.getDefaultSharedPreferences(activity)
                    .edit()
                    .putString(PREF_SKIPPED_UPDATE_VERSION, version.trim())
                    .apply();
            lastUpdateJson = "null";
            pushUpdateAvailable("null");
        }

        @JavascriptInterface
        public void refreshNotices() {
            refreshNoticesAsync(true);
        }
    }
}
