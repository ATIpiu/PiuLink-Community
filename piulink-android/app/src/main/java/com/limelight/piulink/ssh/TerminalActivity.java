package com.limelight.piulink.ssh;

import androidx.core.content.ContextCompat;

import com.limelight.utils.ThemedActivity;
import com.limelight.utils.TouchDialog;
import com.limelight.utils.UiHelper;

import android.annotation.SuppressLint;
import android.app.AlertDialog;
import android.content.Context;
import android.content.res.Configuration;
import android.graphics.Typeface;
import android.os.Bundle;
import android.text.InputType;
import android.text.TextUtils;
import android.util.Base64;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.View;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.ExtractedText;
import android.view.inputmethod.ExtractedTextRequest;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputConnectionWrapper;
import android.webkit.*;
import android.widget.*;
import com.limelight.R;
import java.io.*;
import java.util.*;
import java.util.concurrent.*;

public final class TerminalActivity extends ThemedActivity {
    public static final String EXTRA_COMPANION_HOST = "companion_host";
    public static final String EXTRA_COMPANION_UNIQUE_ID = "companion_unique_id";
    public static final String EXTRA_COMPANION_SESSION_ID = "companion_session_id";
    public static final String EXTRA_COMPANION_SESSION_SHORT_ID = "companion_session_short_id";
    public static final String EXTRA_COMPANION_SESSION_MODE = "companion_session_mode";
    public static final String EXTRA_COMPANION_SESSION_TITLE = "companion_session_title";

    private final ExecutorService work = Executors.newSingleThreadExecutor();
    private final BoundedTaskQueue writes = new BoundedTaskQueue(32);
    private final TerminalInputBuffer.ComposingTracker composingTracker = new TerminalInputBuffer.ComposingTracker();
    private WebView web;
    private LinearLayout toolbar;
    private LinearLayout keyRail;
    private TextView status;
    private TextView companionBadge;
    private SshProfile profile;
    private boolean companionMode;
    private String companionHost;
    private String companionUniqueId;
    private String companionSessionId;
    private String companionShortId;
    private String companionModeName;
    private String companionTitle;
    private boolean companionSessionExited;
    private boolean leaveNoticeShown;
    private volatile TerminalTransport connection;
    private volatile java.net.HttpURLConnection activeHttp;
    private final TerminalOutputGate outputGate = new TerminalOutputGate();
    private volatile ArrayBlockingQueue<Boolean> trustAnswer;
    private AlertDialog dialog;

    private int generation;
    private volatile int terminalGeneration;
    private boolean ready, active;
    private boolean shellReady;
    private final android.os.Handler lifecycle = new android.os.Handler(android.os.Looper.getMainLooper());
    private final Runnable detachIdleTerminal = () -> {
        if (!active) disconnect();
    };
    private boolean authorizationAttempted;
    private int terminalColumns = 80, terminalRows = 24;

    @SuppressLint("SetJavaScriptEnabled")
    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        UiHelper.setLocale(this);
        getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
        int surfaceColor = ContextCompat.getColor(this, R.color.piulink_surface);
        getWindow().setStatusBarColor(surfaceColor);
        getWindow().setNavigationBarColor(surfaceColor);
        companionSessionId = getIntent().getStringExtra(EXTRA_COMPANION_SESSION_ID);
        companionMode = companionSessionId != null && !companionSessionId.isEmpty();
        if (companionMode) {
            companionHost = getIntent().getStringExtra(EXTRA_COMPANION_HOST);
            companionUniqueId = getIntent().getStringExtra(EXTRA_COMPANION_UNIQUE_ID);
            companionShortId = getIntent().getStringExtra(EXTRA_COMPANION_SESSION_SHORT_ID);
            if (companionShortId == null || companionShortId.isEmpty()) {
                companionShortId = companionSessionId.length() > 6 ? companionSessionId.substring(0, 6) : companionSessionId;
            }
            companionModeName = getIntent().getStringExtra(EXTRA_COMPANION_SESSION_MODE);
            if (companionModeName == null || companionModeName.isEmpty()) companionModeName = "standard";
            companionTitle = getIntent().getStringExtra(EXTRA_COMPANION_SESSION_TITLE);
            if (companionTitle == null) companionTitle = "";
        } else {
            profile = new SshProfile(getIntent().getStringExtra("host"), getIntent().getStringExtra("user"), getIntent().getIntExtra("port", 22));
        }

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setFitsSystemWindows(true);
        root.setBackgroundColor(0xff101113);

        toolbar = new LinearLayout(this);
        toolbar.setOrientation(LinearLayout.HORIZONTAL);
        toolbar.setGravity(Gravity.CENTER_VERTICAL);
        toolbar.setBackgroundColor(surfaceColor);
        toolbar.setPadding(dp(8), dp(4), dp(10), dp(4));

        button(toolbar, getString(R.string.ssh_leave), this::leaveTerminal);
        button(toolbar, getString(R.string.ssh_reconnect), this::login);
        if (companionMode) {
            button(toolbar, getString(R.string.terminal_remote_window), this::openCompanionLocalWindow);
            companionBadge = new TextView(this);
            companionBadge.setPadding(dp(8), dp(3), dp(8), dp(3));
            companionBadge.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
            companionBadge.setSingleLine(true);
            companionBadge.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
            updateCompanionBadge();
            toolbar.addView(companionBadge);
        } else {
            button(toolbar, getString(R.string.ssh_repair_connection), () -> {
                authorizationAttempted = false;
                repairAuthorization();
            });
        }

        status = new TextView(this);
        status.setPadding(dp(8), dp(2), dp(4), dp(2));
        status.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
        status.setTextColor(ContextCompat.getColor(this, R.color.piulink_text_secondary));
        status.setSingleLine(true);
        status.setEllipsize(TextUtils.TruncateAt.END);
        status.setGravity(Gravity.CENTER_VERTICAL | Gravity.END);
        status.setText(companionMode
                ? companionStatusLabel(getString(R.string.terminal_preparing))
                : profile.label());
        status.setOnClickListener(v -> {
            CharSequence full = status.getText();
            if (full != null && full.length() > 0) {
                Toast.makeText(this, full, Toast.LENGTH_SHORT).show();
            }
        });
        toolbar.addView(status, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        root.addView(toolbar, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        View topDivider = new View(this);
        topDivider.setBackgroundColor(ContextCompat.getColor(this, R.color.piulink_divider));
        root.addView(topDivider, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, Math.max(1, dp(1))));

        web = new TerminalWebView(this);
        web.setBackgroundColor(0xff101113);
        WebSettings settings = web.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setAllowFileAccess(false);
        settings.setAllowContentAccess(false);
        settings.setAllowFileAccessFromFileURLs(false);
        settings.setAllowUniversalAccessFromFileURLs(false);
        settings.setDomStorageEnabled(false);
        settings.setDatabaseEnabled(false);
        settings.setGeolocationEnabled(false);
        settings.setSupportMultipleWindows(false);
        settings.setBlockNetworkLoads(true);
        settings.setMixedContentMode(WebSettings.MIXED_CONTENT_NEVER_ALLOW);
        settings.setSaveFormData(false);
        web.addJavascriptInterface(new Bridge(), "PiuTerminal");
        web.setWebViewClient(new WebViewClient() {
            @Override public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) { return true; }
            @Override public WebResourceResponse shouldInterceptRequest(WebView view, WebResourceRequest request) {
                String path = request.getUrl().getPath();
                try {
                    if (!"https".equals(request.getUrl().getScheme()) || !"terminal.piulink.invalid".equals(request.getUrl().getHost()) ||
                            path == null || !path.matches("/terminal/[A-Za-z0-9_./-]+") || path.contains(".."))
                        return new WebResourceResponse("text/plain", "UTF-8", 404, "Not Found",
                                Collections.emptyMap(), new ByteArrayInputStream(new byte[0]));
                    String mime = path.endsWith(".js") ? "application/javascript" : path.endsWith(".css") ? "text/css" : "text/html";
                    return new WebResourceResponse(mime, "UTF-8", getAssets().open(path.substring(1)));
                } catch (IOException e) {
                    return new WebResourceResponse("text/plain", "UTF-8", 404, "Not Found",
                            Collections.emptyMap(), new ByteArrayInputStream(new byte[0]));
                }
            }
        });
        root.addView(web, new LinearLayout.LayoutParams(-1, 0, 1));

        View bottomDivider = new View(this);
        bottomDivider.setBackgroundColor(ContextCompat.getColor(this, R.color.piulink_divider));
        root.addView(bottomDivider, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, Math.max(1, dp(1))));

        HorizontalScrollView keys = new HorizontalScrollView(this);
        keys.setHorizontalScrollBarEnabled(false);
        keys.setBackgroundColor(surfaceColor);
        keyRail = new LinearLayout(this);
        keyRail.setOrientation(LinearLayout.HORIZONTAL);
        keyRail.setGravity(Gravity.CENTER_VERTICAL);
        keyRail.setPadding(dp(6), dp(3), dp(6), dp(3));
        String[] labels = {"Esc", "Tab", "Ctrl-C", "Ctrl-D", "Ctrl-B", "↑", "↓", "←", "→"};
        String[] codes = {"\u001b", "\t", "\u0003", "\u0004", "\u0002", "\u001b[A", "\u001b[B", "\u001b[D", "\u001b[C"};
        for (int i = 0; i < labels.length; i++) {
            final String code = codes[i];
            keyButton(keyRail, labels[i], () -> {
                composingTracker.reset();
                send(code);
            });
        }
        keys.addView(keyRail);
        root.addView(keys, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        setContentView(root);
        applyCompactMetricsForConfig(getResources().getConfiguration());
        web.loadUrl("https://terminal.piulink.invalid/terminal/index.html");
    }

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        applyCompactMetricsForConfig(newConfig);
    }

    private void applyCompactMetricsForConfig(Configuration config) {
        boolean landscape = config != null && config.orientation == Configuration.ORIENTATION_LANDSCAPE;
        int vPad = dp(landscape ? 2 : 4);
        int btnHeight = dp(landscape ? 30 : 36);
        if (toolbar != null) {
            toolbar.setPadding(dp(8), vPad, dp(10), vPad);
            for (int i = 0; i < toolbar.getChildCount(); i++) {
                View child = toolbar.getChildAt(i);
                if (child instanceof Button) {
                    ((Button) child).setMinHeight(btnHeight);
                    child.setMinimumHeight(btnHeight);
                }
            }
        }
        if (keyRail != null) {
            keyRail.setPadding(dp(6), dp(landscape ? 1 : 3), dp(6), dp(landscape ? 1 : 3));
            int keyHeight = dp(landscape ? 28 : 34);
            for (int i = 0; i < keyRail.getChildCount(); i++) {
                View child = keyRail.getChildAt(i);
                if (child instanceof Button) {
                    ((Button) child).setMinHeight(keyHeight);
                    child.setMinimumHeight(keyHeight);
                }
            }
        }
        if (companionBadge != null) {
            companionBadge.setVisibility(landscape ? View.GONE : View.VISIBLE);
        }
    }

    private int dp(int value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }

    private void button(LinearLayout parent, String label, Runnable action) {
        Button button = new Button(this);
        button.setText(label);
        button.setAllCaps(false);
        button.setSingleLine(true);
        button.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        button.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        button.setTextColor(ContextCompat.getColor(this, R.color.piulink_text_primary));
        button.setBackgroundResource(R.drawable.bg_dialog_choice);
        button.setMinWidth(0);
        button.setMinimumWidth(0);
        button.setMinHeight(dp(34));
        button.setMinimumHeight(dp(34));
        button.setPadding(dp(10), dp(2), dp(10), dp(2));
        button.setStateListAnimator(null);
        button.setOnClickListener(v -> action.run());
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        lp.setMarginEnd(dp(4));
        parent.addView(button, lp);
    }

    private void keyButton(LinearLayout parent, String label, Runnable action) {
        Button button = new Button(this);
        button.setText(label);
        button.setAllCaps(false);
        button.setSingleLine(true);
        button.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
        button.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
        button.setTextColor(ContextCompat.getColor(this, R.color.piulink_text_primary));
        button.setBackgroundResource(R.drawable.bg_dialog_choice);
        button.setMinWidth(dp(40));
        button.setMinimumWidth(dp(40));
        button.setMinHeight(dp(32));
        button.setMinimumHeight(dp(32));
        button.setPadding(dp(10), dp(2), dp(10), dp(2));
        button.setStateListAnimator(null);
        button.setOnClickListener(v -> action.run());
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        lp.setMarginEnd(dp(4));
        parent.addView(button, lp);
    }

    private final class TerminalWebView extends WebView {
        TerminalWebView(Context context) {
            super(context);
        }

        @Override
        public InputConnection onCreateInputConnection(EditorInfo outAttrs) {
            InputConnection base = super.onCreateInputConnection(outAttrs);
            if (outAttrs != null) {
                outAttrs.inputType = InputType.TYPE_CLASS_TEXT
                        | InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD
                        | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;
                outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN
                        | EditorInfo.IME_FLAG_NO_EXTRACT_UI
                        | EditorInfo.IME_ACTION_NONE;
            }
            if (base == null) {
                return null;
            }
            return new InputConnectionWrapper(base, false) {
                @Override
                public boolean setComposingText(CharSequence text, int newCursorPosition) {
                    String delta = composingTracker.onComposingText(text);
                    if (!delta.isEmpty()) {
                        send(delta);
                    }
                    return true;
                }

                @Override
                public boolean commitText(CharSequence text, int newCursorPosition) {
                    String delta = composingTracker.onCommitText(text);
                    if (!delta.isEmpty()) {
                        send("\n".equals(delta) ? "\r" : delta);
                    }
                    return true;
                }

                @Override
                public boolean finishComposingText() {
                    composingTracker.onFinishComposing();
                    return true;
                }

                @Override
                public boolean setComposingRegion(int start, int end) {
                    composingTracker.reset();
                    return true;
                }

                @Override
                public boolean deleteSurroundingText(int beforeLength, int afterLength) {
                    if (beforeLength > 0 && afterLength == 0) {
                        String delta = composingTracker.onDeleteSurrounding(beforeLength, 0);
                        if (!delta.isEmpty()) {
                            send(delta);
                        }
                        return true;
                    }
                    return super.deleteSurroundingText(beforeLength, afterLength);
                }

                @Override
                public CharSequence getTextBeforeCursor(int n, int flags) {
                    return "";
                }

                @Override
                public CharSequence getTextAfterCursor(int n, int flags) {
                    return "";
                }

                @Override
                public ExtractedText getExtractedText(ExtractedTextRequest request, int flags) {
                    ExtractedText empty = new ExtractedText();
                    empty.text = "";
                    empty.startOffset = 0;
                    empty.selectionStart = 0;
                    empty.selectionEnd = 0;
                    return empty;
                }

                @Override
                public boolean performEditorAction(int editorAction) {
                    composingTracker.onFinishComposing();
                    send("\r");
                    return true;
                }

                @Override
                public boolean sendKeyEvent(KeyEvent event) {
                    if (event != null && event.getAction() == KeyEvent.ACTION_DOWN) {
                        if (event.getKeyCode() == KeyEvent.KEYCODE_DEL && composingTracker.hasActiveComposing()) {
                            String delta = composingTracker.onDeleteSurrounding(1, 0);
                            if (!delta.isEmpty()) {
                                send(delta);
                            }
                            return true;
                        }
                        composingTracker.onFinishComposing();
                    }
                    return super.sendKeyEvent(event);
                }
            };
        }
    }
    @Override public void onBackPressed() {
        leaveTerminal();
    }
    private void leaveTerminal() {
        if (companionMode && !companionSessionExited && !leaveNoticeShown) {
            leaveNoticeShown = true;
            Toast.makeText(this, R.string.terminal_background_running_notice, Toast.LENGTH_SHORT).show();
        }
        finish();
    }
    private boolean isCompanionAdmin() {
        return "admin".equalsIgnoreCase(companionModeName);
    }
    private String companionBadgeText() {
        String modeLabel = getString(isCompanionAdmin()
                ? R.string.terminal_mode_admin
                : R.string.terminal_mode_standard);
        return "#" + companionShortId + " [" + modeLabel + "]";
    }
    private String companionStatusLabel(String stateText) {
        StringBuilder sb = new StringBuilder();
        sb.append(companionBadgeText());
        if (companionTitle != null && !companionTitle.isEmpty()) sb.append(" · ").append(companionTitle);
        else if (companionHost != null && !companionHost.isEmpty()) sb.append(" · ").append(companionHost);
        if (stateText != null && !stateText.isEmpty()) sb.append(" · ").append(stateText);
        return sb.toString();
    }
    private void updateCompanionBadge() {
        if (companionBadge == null) return;
        companionBadge.setText(companionBadgeText());
        companionBadge.setTextColor(isCompanionAdmin() ? 0xFFF59E0B : 0xFF60A5FA);
    }
    private void openCompanionLocalWindow() {
        if (!companionMode || isFinishing() || isDestroyed()) return;
        Toast.makeText(this, R.string.terminal_opening_remote_window, Toast.LENGTH_SHORT).show();
        final java.lang.ref.WeakReference<TerminalActivity> selfRef = new java.lang.ref.WeakReference<>(this);
        final String host = companionHost;
        final String uid = companionUniqueId;
        final String sid = companionSessionId;
        final String shortId = companionShortId;
        work.execute(() -> {
            TerminalActivity act = selfRef.get();
            if (act == null || act.isFinishing() || act.isDestroyed()) return;
            try {
                CompanionTerminalClient.openLocalWindow(act.getApplicationContext(), host, uid, null, sid);
                act.runOnUiThread(() -> {
                    TerminalActivity cur = selfRef.get();
                    if (cur != null && !cur.isFinishing() && !cur.isDestroyed()) {
                        Toast.makeText(cur, cur.getString(R.string.terminal_opened_remote_window, shortId), Toast.LENGTH_SHORT).show();
                    }
                });
            } catch (Exception e) {
                act.runOnUiThread(() -> {
                    TerminalActivity cur = selfRef.get();
                    if (cur != null && !cur.isFinishing() && !cur.isDestroyed()) {
                        String detail = e.getMessage() != null ? e.getMessage() : cur.getString(R.string.terminal_please_retry);
                        Toast.makeText(cur, cur.getString(R.string.terminal_open_remote_window_failed, detail), Toast.LENGTH_LONG).show();
                    }
                });
            }
        });
    }
    @Override protected void onStart() {
        super.onStart(); active = true;
        lifecycle.removeCallbacks(detachIdleTerminal);
        if (ready && connection == null) web.post(this::login);
    }
    @Override protected void onStop() {
        active = false;
        if (shellReady && connection != null && !isFinishing()) {
            lifecycle.postDelayed(detachIdleTerminal, 30_000L);
            super.onStop();
            return;
        }
        disconnect();
        if (dialog != null) dialog.dismiss();
        status.setText(companionMode
                ? companionStatusLabel(getString(R.string.terminal_detached_running))
                : getString(R.string.ssh_detached));
        super.onStop();
    }
    @Override protected void onDestroy() {
        disconnect(); work.shutdownNow(); writes.shutdownNow();

        web.removeJavascriptInterface("PiuTerminal"); web.destroy(); super.onDestroy();
    }
    private void setActiveHttp(java.net.HttpURLConnection http) {
        activeHttp = http;
    }

    private void disconnect() {
        lifecycle.removeCallbacks(detachIdleTerminal);
        shellReady = false;
        composingTracker.reset();
        writes.clearPending();
        generation++; terminalGeneration++;
        outputGate.reset(terminalGeneration);
        ArrayBlockingQueue<Boolean> pending = trustAnswer;
        if (pending != null) pending.offer(false);
        java.net.HttpURLConnection http = activeHttp; activeHttp = null;
        if (http != null) new Thread(http::disconnect, "ssh-http-cancel").start();
        TerminalTransport old = connection; connection = null;
        if (old != null) { old.cancel(); new Thread(old::close, "ssh-detach").start(); }
    }
    private void later(int token, Runnable action) {
        runOnUiThread(() -> { if (active && !isFinishing() && generation == token) action.run(); });
    }
    private void login() {
        if (!ready || !active || isFinishing()) return;
        disconnect();
        if (dialog != null) dialog.dismiss();
        final int token = generation;
        if (companionMode) {
            connectCompanion(token);
            return;
        }
        status.setText(R.string.ssh_connecting_key);
        work.execute(() -> {
            try (DeviceSshIdentity identity = DeviceSshIdentity.load(this)) {
                // Profiles created from the terminal tab predate platform metadata.
                // Resolve the Host platform before choosing the remote shell command.
                boolean windows = getSharedPreferences("ssh_platform", 0).getBoolean(profile.host, getIntent().getBooleanExtra("windows_account", false));
                java.net.HttpURLConnection probe = null;
                try {
                    probe = ComputerSsh.openCompanionRequest(this, profile.host, "/v1/ssh", null,
                            "GET", null, 2000, 2000, this::setActiveHttp);
                    if (probe.getResponseCode() == 200) {
                        try (InputStream in = probe.getInputStream()) {
                            String bodyText = ComputerSsh.readBoundedUtf8(in);
                            windows = "windows".equals(new org.json.JSONObject(bodyText).optString("platform"));
                            getSharedPreferences("ssh_platform", 0).edit().putBoolean(profile.host, windows).apply();
                        }
                    }
                } catch (Exception ignored) { }
                finally { activeHttp = null; if (probe != null) probe.disconnect(); }
                final boolean hostWindows = windows;
                byte[] key = identity.privateKey.clone();
                runOnUiThread(() -> {
                    if (!active || isFinishing() || generation != token) { Arrays.fill(key, (byte) 0); return; }
                    getIntent().putExtra("windows_account", hostWindows);
                    connect(key);
                });
            } catch (Exception e) { later(token, () -> showError(e)); }
        });
    }
    private void repairAuthorization() {
        disconnect();
        final int token = generation;
        authorizationAttempted = true;
        status.setText(R.string.ssh_repairing_wait_pc);
        work.execute(() -> {
            java.net.HttpURLConnection request = null;
            try (DeviceSshIdentity identity = DeviceSshIdentity.load(this)) {
                byte[] body = new org.json.JSONObject().put("publicKey", identity.publicKey)
                    .put("deviceName", android.os.Build.MANUFACTURER + " " + android.os.Build.MODEL).toString().getBytes(java.nio.charset.StandardCharsets.UTF_8);
                request = ComputerSsh.openCompanionRequest(this, profile.host, "/v1/ssh/authorize", null,
                        "POST", body, 7000, 120000, this::setActiveHttp);
                int code = request.getResponseCode();
                if (code != 200) throw new IOException(code == 403
                        ? getString(R.string.ssh_repair_denied)
                        : getString(R.string.ssh_repair_http_error, code));
                String responseText;
                try (InputStream in = request.getInputStream()) {
                    responseText = ComputerSsh.readBoundedUtf8(in);
                }
                org.json.JSONObject result = new org.json.JSONObject(responseText);
                String user = result.getString("username"); int port = result.getInt("port");
                boolean windows = "windows".equals(result.optString("platform"));
                later(token, () -> {
                    SshProfile previous = profile;
                    profile = new SshProfile(profile.host, user, port);
                    try {
                        profile.replace(this, previous);
                    } catch (IllegalStateException error) {
                        status.setText(R.string.ssh_storage_error);
                        return;
                    }
                    getIntent().putExtra("windows_account", windows);
                    getSharedPreferences("ssh_platform", 0).edit().putBoolean(profile.host, windows).apply();
                    login();
                });
            } catch (Exception error) { later(token, () -> status.setText(getString(R.string.ssh_repair_incomplete, String.valueOf(error.getMessage())))); }
            finally { activeHttp = null; if (request != null) request.disconnect(); }
        });
    }
    private void connectCompanion(int token) {
        companionSessionExited = false;
        CompanionTerminalTransport transport = new CompanionTerminalTransport(
                this, companionHost, companionUniqueId, companionSessionId,
                new CompanionTerminalTransport.MetaListener() {
                    @Override public void onMeta(CompanionTerminalProtocol.SessionInfo info) {
                        later(token, () -> {
                            if (info.shortId != null && !info.shortId.isEmpty()) companionShortId = info.shortId;
                            if (info.mode != null && !info.mode.isEmpty()) companionModeName = info.mode;
                            String display = info.displayTitle();
                            if (display != null && !display.isEmpty()) companionTitle = display;
                            updateCompanionBadge();
                            if (!companionSessionExited) {
                                status.setText(companionStatusLabel(getString(R.string.ssh_connected)));
                            }
                        });
                    }
                    @Override public void onExit(int exitCode) {
                        later(token, () -> {
                            companionSessionExited = true;
                            status.setText(companionStatusLabel(getString(R.string.terminal_exited_code, exitCode)));
                        });
                    }
                });
        connection = transport;
        transport.resize(terminalColumns, terminalRows);
        status.setText(companionStatusLabel(getString(R.string.ssh_connecting)));
        work.execute(() -> {
            try {
                transport.connect();
                openShell(transport, token);
            } catch (Exception e) {
                transport.close();
                later(token, () -> {
                    if (connection == transport) connection = null;
                    showCompanionError(e);
                });
            }
        });
    }
    private void showCompanionError(Exception e) {
        String detail = e.getMessage() != null && !e.getMessage().isEmpty()
                ? e.getMessage()
                : e.getClass().getSimpleName();
        status.setText(companionStatusLabel(getString(R.string.terminal_connect_failed, detail)));
    }
    private void connect(byte[] key) {
        final int token = generation;
        TerminalTransport ssh;
        ssh = new SshConnection(getIntent().getBooleanExtra("windows_account",
                getSharedPreferences("ssh_platform", 0).getBoolean(profile.host, false)));
        connection = ssh;
        // Cache WebView dimensions even when its first resize preceded login.
        ssh.resize(terminalColumns, terminalRows);
        status.setText(R.string.ssh_connecting);
        work.execute(() -> {
            try {
                ssh.connect(profile, key, getSharedPreferences("ssh_trusted_hosts", 0), (endpoint, fingerprint) -> {
                    ArrayBlockingQueue<Boolean> answer = new ArrayBlockingQueue<>(1); trustAnswer = answer;
                    if (connection != ssh) answer.offer(false);
                    later(token, () -> {
                        dialog = new TouchDialog(this).setTitle(R.string.ssh_trust_title)
                            .setMessage(endpoint + "\n\n" + fingerprint + "\n\n" + getString(R.string.ssh_trust_detail))
                            .setPositiveButton(R.string.ssh_trust, (d, w) -> answer.offer(true))
                            .setNegativeButton(android.R.string.cancel, (d, w) -> answer.offer(false))
                            .setOnCancelListener(d -> answer.offer(false)).show();
                    });
                    try { return Boolean.TRUE.equals(answer.poll(90, TimeUnit.SECONDS)); }
                    catch (Exception e) { return false; }
                    finally { trustAnswer = null; }
                });
                openShell(ssh, token);
            } catch (Exception e) {
                ssh.close();
                later(token, () -> { connection = null; showError(e); });
            } finally { if (key != null) Arrays.fill(key, (byte) 0); }
        });
    }
    private void showError(Exception e) {
        StringBuilder diagnostic = new StringBuilder();
        Throwable cause = e;
        while (cause != null) {
            if (cause.getMessage() != null) diagnostic.append(' ').append(cause.getMessage());
            cause = cause.getCause();
        }
        String message = diagnostic.toString().toLowerCase(Locale.ROOT);
        int explanation = message.contains("auth fail") || message.contains("authentication") ? R.string.ssh_auth_failed :
                message.contains("unknownhost") || message.contains("unknown host") ? R.string.ssh_unknown_host :
                message.contains("timeout") || message.contains("timed out") ? R.string.ssh_timeout :
                message.contains("refused") ? R.string.ssh_refused :
                message.contains("hostkey") || message.contains("host key") ? R.string.ssh_host_key_failed :
                R.string.ssh_failed;
        if (explanation == R.string.ssh_auth_failed && !authorizationAttempted) { repairAuthorization(); return; }
        status.setText(getString(explanation) + "\n" + e.getClass().getSimpleName() + ": " + e.getMessage());
    }
    private void openShell(TerminalTransport ssh, int token) throws Exception {
        final int streamToken = ++terminalGeneration;
        outputGate.reset(streamToken);
        if (terminalGeneration != streamToken || connection != ssh) return;
        InputStream stream = ssh.openShell(!companionMode && getIntent().getBooleanExtra("windows_account", getSharedPreferences("ssh_platform", 0).getBoolean(profile.host, false)));
        later(token, () -> {
            if (terminalGeneration == streamToken) {
                shellReady = true;
                web.evaluateJavascript("resetTerminal()", null);
                status.setText(companionMode
                        ? companionStatusLabel(getString(R.string.ssh_connected))
                        : profile.label() + " · " + getString(R.string.ssh_connected));
            }
        });
        new Thread(() -> {
            try (InputStream output = stream) {
                byte[] buffer = new byte[8192]; int count;
                while (terminalGeneration == streamToken && (count = output.read(buffer)) != -1) {
                    String encoded = Base64.encodeToString(buffer, 0, count, Base64.NO_WRAP);
                    TerminalOutputGate.Frame frame = outputGate.begin(streamToken);
                    if (frame == null) break;
                    runOnUiThread(() -> {
                        if (generation == token && terminalGeneration == streamToken && !isFinishing()) web.evaluateJavascript("receive('" + encoded + "'," + frame.id + ")", null);
                        else outputGate.acknowledge(frame.id);
                    });
                    if (!frame.rendered.await(10, TimeUnit.SECONDS)) throw new IOException("Terminal rendering timed out");
                }
                later(token, () -> { if (terminalGeneration == streamToken) {
                    if (companionMode) {
                        if (ssh.sessionEnded()) {
                            companionSessionExited = true;
                            Integer code = ssh instanceof CompanionTerminalTransport ? ((CompanionTerminalTransport) ssh).getExitCode() : null;
                            status.setText(companionStatusLabel(code != null
                                    ? getString(R.string.terminal_exited_code, code)
                                    : getString(R.string.terminal_exited)));
                        } else {
                            status.setText(companionStatusLabel(getString(R.string.terminal_detached_running)));
                        }
                    } else if (ssh.sessionEnded()) status.setText(R.string.ssh_powershell_ended);
                    else status.setText(R.string.ssh_detached);
                }});
            } catch (Exception e) {
                later(token, () -> { if (terminalGeneration == streamToken) {
                    if (companionMode) showCompanionError(e);
                    else showError(e);
                }});
            }
            finally {
                ssh.close();
                runOnUiThread(() -> {
                    if (generation == token && connection == ssh) {
                        shellReady = false;
                        connection = null;
                    }
                });
            }
        }, "ssh-output").start();
    }
    private void send(String data) { send(data, false); }

    private void send(String data, boolean binary) {
        TerminalTransport ssh = connection; int token = generation, streamToken = terminalGeneration;
        if (!active || ssh == null || data == null) return;
        if (data.length() > 65536) { status.setText(R.string.ssh_input_too_large); return; }
        OutputStream destination = ssh.captureInput();
        if (destination == null) return;
        if (!writes.submit(() -> {
            if (terminalGeneration != streamToken) return;
            try {
                if (binary) ssh.sendBytes(destination, data.getBytes(java.nio.charset.StandardCharsets.ISO_8859_1));
                else ssh.send(destination, data);
            } catch (IOException e) { later(token, () -> {
                if (terminalGeneration == streamToken) {
                    if (companionMode) showCompanionError(e);
                    else showError(e);
                }
            }); }
        })) status.setText(R.string.ssh_input_busy);
    }
    private final class Bridge {
        @JavascriptInterface public void ready() { runOnUiThread(() -> { ready = true; login(); }); }
        @JavascriptInterface public void input(String data) { runOnUiThread(() -> send(data)); }
        @JavascriptInterface public void binaryInput(String data) { runOnUiThread(() -> send(data, true)); }
        @JavascriptInterface public void drained(int frameId) { outputGate.acknowledge(frameId); }
        @JavascriptInterface public void resize(int cols, int rows) {
            runOnUiThread(() -> {
                terminalColumns = Math.max(2, Math.min(500, cols));
                terminalRows = Math.max(2, Math.min(300, rows));
                TerminalTransport ssh = connection;
                int streamToken = terminalGeneration;
                int width = terminalColumns, height = terminalRows;
                if (active && ssh != null) writes.submitLatest(() -> {
                    if (connection == ssh && terminalGeneration == streamToken) ssh.resize(width, height);
                });
            });
        }
    }
}
