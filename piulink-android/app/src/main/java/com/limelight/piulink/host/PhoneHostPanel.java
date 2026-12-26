package com.limelight.piulink.host;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import android.text.InputFilter;
import android.text.InputType;
import android.text.TextUtils;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.EditText;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.Switch;
import android.widget.TextView;
import android.widget.Toast;

import androidx.core.content.ContextCompat;

import com.google.zxing.BarcodeFormat;
import com.google.zxing.common.BitMatrix;
import com.google.zxing.qrcode.QRCodeWriter;
import com.limelight.R;
import com.limelight.utils.FluidMotion;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * Minimalist Windows-aligned "Local Access / Phone Host" panel for Android.
 * Follows the exact V6.6 Matte Glass hierarchy:
 * 1. Local Access hero card (Title + Switch + 1-line status + compact copy rows on active + inline PIN bar on demand)
 * 2. Remote Invite card (Title + Switch + compact copy/rotate chips on active)
 * 3. Access & Control grouped list (Screen capture, Accessibility touch, Paired devices, Host name & port)
 */
public final class PhoneHostPanel extends ScrollView {
    private static final int DEFAULT_PORT = 48989;

    private final Activity activity;
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final ExecutorService bgExecutor = Executors.newSingleThreadExecutor(r -> {
        Thread t = new Thread(r, "piulink-host-ui");
        t.setDaemon(true);
        return t;
    });

    private final PhoneHostService.StatusListener statusListener = this::onSnapshotReceived;
    private boolean listenerRegistered;
    private boolean syncingSwitches;
    private boolean peersExpanded;

    // Section 1: Local Access card
    private final Switch hostSwitch;
    private final View statusDot;
    private final TextView statusLine;
    private final LinearLayout activeDetailsBox;
    private final TextView addressValue;
    private final TextView passwordValue;
    private final TextView fingerprintValue;
    private final LinearLayout approvalBar;
    private final TextView approvalLabel;
    private final LinearLayout pinBar;
    private final TextView pinLabel;
    private final EditText pinInput;
    private final TextView networkOnlyLink;

    // Section 2: Remote Invite card
    private final Switch inviteSwitch;
    private final TextView inviteSubtitle;
    private final LinearLayout inviteActionsRow;

    // Section 3: Grouped settings list
    private final TextView projectionBadge;
    private final TextView accessibilityBadge;
    private final TextView peersBadge;
    private LinearLayout peersDrawer;
    private final TextView configBadge;

    private PhoneHostService.HostSnapshot currentSnapshot;
    private String currentLocalIp = "";
    private String currentAccessPassword = "";
    private String currentPendingApproval = "";
    private int currentPairedCount = 0;
    private String currentInviteCode = "";
    private boolean currentInviteEnabled = false;

    public PhoneHostPanel(Activity activity) {
        super(activity);
        this.activity = activity;
        setFillViewport(true);
        setBackgroundColor(color(R.color.piulink_background));

        LinearLayout container = new LinearLayout(activity);
        container.setOrientation(LinearLayout.VERTICAL);
        container.setPadding(dp(16), dp(14), dp(16), dp(28));
        addView(container, new LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        // ================= 1. Local Access Card =================
        LinearLayout hostCard = createCard();
        container.addView(hostCard, cardMargin(0));

        LinearLayout hostHead = new LinearLayout(activity);
        hostHead.setOrientation(LinearLayout.HORIZONTAL);
        hostHead.setGravity(Gravity.CENTER_VERTICAL);
        hostCard.addView(hostHead, matchWrap());

        TextView hostTitle = new TextView(activity);
        hostTitle.setText(R.string.nav_phone_host);
        hostTitle.setTextSize(17);
        hostTitle.setTypeface(Typeface.DEFAULT_BOLD);
        hostTitle.setTextColor(color(R.color.piulink_text_primary));
        hostHead.addView(hostTitle, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        hostSwitch = new Switch(activity);
        hostSwitch.setOnCheckedChangeListener((btn, checked) -> {
            if (syncingSwitches) return;
            if (checked) {
                String name = PhoneHostService.getSavedDeviceName(activity);
                int port = PhoneHostService.getSavedBasePort(activity);
                PhoneHostProjectionActivity.launchForStart(activity, name, port);
            } else {
                PhoneHostService.stopService(activity);
            }
        });
        hostHead.addView(hostSwitch, wrapContent());

        LinearLayout statusRow = new LinearLayout(activity);
        statusRow.setOrientation(LinearLayout.HORIZONTAL);
        statusRow.setGravity(Gravity.CENTER_VERTICAL);
        LinearLayout.LayoutParams statusLp = matchWrap();
        statusLp.topMargin = dp(8);
        hostCard.addView(statusRow, statusLp);

        statusDot = new View(activity);
        LinearLayout.LayoutParams dotLp = new LinearLayout.LayoutParams(dp(8), dp(8));
        dotLp.rightMargin = dp(8);
        statusRow.addView(statusDot, dotLp);

        statusLine = new TextView(activity);
        statusLine.setTextSize(13.5f);
        statusLine.setTextColor(color(R.color.piulink_text_secondary));
        statusLine.setSingleLine(true);
        statusLine.setEllipsize(TextUtils.TruncateAt.END);
        statusRow.addView(statusLine, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        // Optional lightweight link when stopped (for headless/emulator or deferred capture)
        networkOnlyLink = new TextView(activity);
        networkOnlyLink.setText("仅开启网络服务 ›");
        networkOnlyLink.setTextSize(12.5f);
        networkOnlyLink.setTextColor(color(R.color.piulink_blue));
        networkOnlyLink.setPadding(0, dp(10), dp(8), dp(2));
        networkOnlyLink.setOnClickListener(v -> {
            String name = PhoneHostService.getSavedDeviceName(activity);
            int port = PhoneHostService.getSavedBasePort(activity);
            PhoneHostService.startService(activity, name, port, Activity.RESULT_CANCELED, null);
        });
        hostCard.addView(networkOnlyLink, wrapContent());

        // Active details (only visible while running)
        activeDetailsBox = new LinearLayout(activity);
        activeDetailsBox.setOrientation(LinearLayout.VERTICAL);
        activeDetailsBox.setVisibility(GONE);
        LinearLayout.LayoutParams detLp = matchWrap();
        detLp.topMargin = dp(12);
        hostCard.addView(activeDetailsBox, detLp);

        activeDetailsBox.addView(createDivider(), dividerParams(0, dp(10)));

        addressValue = addCopyableInfoRow(activeDetailsBox, "局域网地址", () -> {
            copyText("本机地址", formatAddress(currentSnapshot));
        }, null, null);
        passwordValue = addCopyableInfoRow(activeDetailsBox, "连接密码", () -> {
            copyText("连接密码", currentAccessPassword);
        }, "更换", this::rotateAccessPassword);
        fingerprintValue = addCopyableInfoRow(activeDetailsBox, "设备指纹", () -> {
            String fp = currentSnapshot != null ? currentSnapshot.fingerprint : "";
            copyText("设备指纹", fp);
        }, null, null);

        // Inline Approval bar (only visible when a client requests owner approval via Device Access v1)
        approvalBar = new LinearLayout(activity);
        approvalBar.setOrientation(LinearLayout.VERTICAL);
        approvalBar.setPadding(dp(12), dp(12), dp(12), dp(12));
        approvalBar.setBackground(roundRect(color(R.color.airbuddy_pair_badge_bg), color(R.color.airbuddy_pair_badge_rim), dp(12), dp(1)));
        approvalBar.setVisibility(GONE);
        LinearLayout.LayoutParams appLp = matchWrap();
        appLp.topMargin = dp(12);
        hostCard.addView(approvalBar, appLp);

        approvalLabel = new TextView(activity);
        approvalLabel.setText("新设备请求连接本机");
        approvalLabel.setTextSize(13.5f);
        approvalLabel.setTypeface(Typeface.DEFAULT_BOLD);
        approvalLabel.setTextColor(color(R.color.piulink_text_primary));
        approvalBar.addView(approvalLabel, matchWrap());

        LinearLayout appRow = new LinearLayout(activity);
        appRow.setOrientation(LinearLayout.HORIZONTAL);
        LinearLayout.LayoutParams appRowLp = matchWrap();
        appRowLp.topMargin = dp(8);
        approvalBar.addView(appRow, appRowLp);

        TextView approveBtn = createPillButton("批准连接", true);
        approveBtn.setOnClickListener(v -> decideApproval(true));
        LinearLayout.LayoutParams abLp = new LinearLayout.LayoutParams(0, dp(36), 1f);
        abLp.rightMargin = dp(8);
        appRow.addView(approveBtn, abLp);

        TextView denyBtn = createPillButton("拒绝", false);
        denyBtn.setOnClickListener(v -> decideApproval(false));
        appRow.addView(denyBtn, new LinearLayout.LayoutParams(dp(76), dp(36)));

        // Inline PIN bar (only visible when a client requests pairing)
        pinBar = new LinearLayout(activity);
        pinBar.setOrientation(LinearLayout.VERTICAL);
        pinBar.setPadding(dp(12), dp(12), dp(12), dp(12));
        pinBar.setBackground(roundRect(color(R.color.airbuddy_pair_badge_bg), color(R.color.airbuddy_pair_badge_rim), dp(12), dp(1)));
        pinBar.setVisibility(GONE);
        LinearLayout.LayoutParams pinLp = matchWrap();
        pinLp.topMargin = dp(12);
        hostCard.addView(pinBar, pinLp);

        pinLabel = new TextView(activity);
        pinLabel.setText("输入客户端显示的 4 位 PIN 码");
        pinLabel.setTextSize(13);
        pinLabel.setTypeface(Typeface.DEFAULT_BOLD);
        pinLabel.setTextColor(color(R.color.piulink_text_primary));
        pinBar.addView(pinLabel, matchWrap());

        LinearLayout pinRow = new LinearLayout(activity);
        pinRow.setOrientation(LinearLayout.HORIZONTAL);
        pinRow.setGravity(Gravity.CENTER_VERTICAL);
        LinearLayout.LayoutParams pinRowLp = matchWrap();
        pinRowLp.topMargin = dp(8);
        pinBar.addView(pinRow, pinRowLp);

        pinInput = new EditText(activity);
        pinInput.setHint("0000");
        pinInput.setInputType(InputType.TYPE_CLASS_NUMBER);
        pinInput.setFilters(new InputFilter[]{new InputFilter.LengthFilter(4)});
        pinInput.setGravity(Gravity.CENTER);
        pinInput.setTextSize(16);
        pinInput.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
        pinInput.setTextColor(color(R.color.piulink_text_primary));
        pinInput.setBackground(roundRect(color(R.color.piulink_surface), color(R.color.airbuddy_glass_rim_subtle), dp(10), dp(1)));
        pinInput.setPadding(dp(10), dp(6), dp(10), dp(6));
        LinearLayout.LayoutParams inputLp = new LinearLayout.LayoutParams(dp(92), dp(38));
        inputLp.rightMargin = dp(8);
        pinRow.addView(pinInput, inputLp);

        TextView confirmPinBtn = createPillButton("确认配对", true);
        confirmPinBtn.setOnClickListener(v -> submitPin());
        LinearLayout.LayoutParams cLp = new LinearLayout.LayoutParams(0, dp(38), 1f);
        cLp.rightMargin = dp(8);
        pinRow.addView(confirmPinBtn, cLp);

        TextView rejectPinBtn = createPillButton("拒绝", false);
        rejectPinBtn.setOnClickListener(v -> cancelPin());
        pinRow.addView(rejectPinBtn, new LinearLayout.LayoutParams(dp(64), dp(38)));

        // ================= 2. Remote Invite Card =================
        LinearLayout inviteCard = createCard();
        container.addView(inviteCard, cardMargin(dp(12)));

        LinearLayout invHead = new LinearLayout(activity);
        invHead.setOrientation(LinearLayout.HORIZONTAL);
        invHead.setGravity(Gravity.CENTER_VERTICAL);
        inviteCard.addView(invHead, matchWrap());

        LinearLayout invTitles = new LinearLayout(activity);
        invTitles.setOrientation(LinearLayout.VERTICAL);
        invHead.addView(invTitles, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        TextView invTitle = new TextView(activity);
        invTitle.setText("远程邀请");
        invTitle.setTextSize(16);
        invTitle.setTypeface(Typeface.DEFAULT_BOLD);
        invTitle.setTextColor(color(R.color.piulink_text_primary));
        invTitles.addView(invTitle, matchWrap());

        inviteSubtitle = new TextView(activity);
        inviteSubtitle.setText("关闭 · 外网直连未开启");
        inviteSubtitle.setTextSize(12.5f);
        inviteSubtitle.setTextColor(color(R.color.piulink_text_secondary));
        invTitles.addView(inviteSubtitle, matchWrap());

        inviteSwitch = new Switch(activity);
        inviteSwitch.setOnCheckedChangeListener((btn, checked) -> {
            if (syncingSwitches) return;
            updateInvite(checked ? "enable" : "disable");
        });
        invHead.addView(inviteSwitch, wrapContent());

        inviteActionsRow = new LinearLayout(activity);
        inviteActionsRow.setOrientation(LinearLayout.HORIZONTAL);
        inviteActionsRow.setVisibility(GONE);
        LinearLayout.LayoutParams invActLp = matchWrap();
        invActLp.topMargin = dp(12);
        inviteCard.addView(inviteActionsRow, invActLp);

        TextView copyInvBtn = createPillButton("复制邀请链接", true);
        copyInvBtn.setOnClickListener(v -> copyText("邀请链接", currentInviteCode));
        LinearLayout.LayoutParams ciLp = new LinearLayout.LayoutParams(0, dp(36), 1f);
        ciLp.rightMargin = dp(8);
        inviteActionsRow.addView(copyInvBtn, ciLp);

        TextView qrInvBtn = createPillButton("二维码", false);
        qrInvBtn.setOnClickListener(v -> showInviteQrDialog());
        LinearLayout.LayoutParams qrLp = new LinearLayout.LayoutParams(dp(72), dp(36));
        qrLp.rightMargin = dp(8);
        inviteActionsRow.addView(qrInvBtn, qrLp);

        TextView rotateInvBtn = createPillButton("更换链接", false);
        rotateInvBtn.setOnClickListener(v -> updateInvite("rotate"));
        inviteActionsRow.addView(rotateInvBtn, new LinearLayout.LayoutParams(dp(84), dp(36)));

        // ================= 3. Grouped Access & Control List =================
        LinearLayout groupCard = createCard();
        groupCard.setPadding(0, dp(4), 0, dp(4));
        container.addView(groupCard, cardMargin(dp(12)));

        projectionBadge = addListRow(groupCard, "屏幕共享", () -> {
            if (currentSnapshot != null && currentSnapshot.running) {
                PhoneHostProjectionActivity.launchForAttach(activity);
            } else {
                String name = PhoneHostService.getSavedDeviceName(activity);
                int port = PhoneHostService.getSavedBasePort(activity);
                PhoneHostProjectionActivity.launchForStart(activity, name, port);
            }
        });
        groupCard.addView(createDivider(), dividerParams(dp(16), 0));

        accessibilityBadge = addListRow(groupCard, "远程触控（无障碍）", () ->
                PiuLinkHostInputService.openAccessibilitySettings(activity));
        groupCard.addView(createDivider(), dividerParams(dp(16), 0));

        peersBadge = addListRow(groupCard, "已配对设备", () -> {
            peersExpanded = !peersExpanded;
            peersDrawer.setVisibility(peersExpanded ? VISIBLE : GONE);
            if (peersExpanded) refreshPeersAsync();
        });

        peersDrawer = new LinearLayout(activity);
        peersDrawer.setOrientation(LinearLayout.VERTICAL);
        peersDrawer.setPadding(dp(16), 0, dp(16), dp(12));
        peersDrawer.setVisibility(GONE);
        groupCard.addView(peersDrawer, matchWrap());

        groupCard.addView(createDivider(), dividerParams(dp(16), 0));

        configBadge = addListRow(groupCard, "主机名称与端口", this::showConfigDialog);

        renderSnapshot(PhoneHostService.getLatestSnapshot());
    }

    public void onHostTabSelected() {
        registerIfNeeded();
        refreshState();
    }

    public void refreshState() {
        registerIfNeeded();
        renderSnapshot(PhoneHostService.getLatestSnapshot());
        refreshNativeExtrasAsync();
        refreshInviteAsync();
        if (peersExpanded) refreshPeersAsync();
    }

    private void refreshNativeExtrasAsync() {
        if (!HostNativeBridge.isLoaded()) return;
        bgExecutor.execute(() -> {
            try {
                JSONObject st = new JSONObject(HostNativeBridge.status());
                String ip = st.optString("local_ip", "");
                String pwd = st.optString("access_password", "");
                String pendingApp = st.isNull("pending_approval_client") ? "" : st.optString("pending_approval_client", "");
                int count = st.optInt("paired_count", 0);
                mainHandler.post(() -> {
                    currentLocalIp = ip;
                    currentAccessPassword = pwd;
                    currentPendingApproval = pendingApp;
                    currentPairedCount = count;
                    renderSnapshot(currentSnapshot);
                });
            } catch (Exception ignored) {
            }
        });
    }

    private void decideApproval(boolean allow) {
        bgExecutor.execute(() -> {
            HostNativeBridge.decideApproval(allow);
            mainHandler.post(() -> {
                currentPendingApproval = "";
                Toast.makeText(activity, allow ? "已批准连接" : "已拒绝连接", Toast.LENGTH_SHORT).show();
                refreshNativeExtrasAsync();
                refreshPeersAsync();
            });
        });
    }

    private void rotateAccessPassword() {
        if (!HostNativeBridge.isLoaded()) return;
        bgExecutor.execute(() -> {
            String raw = HostNativeBridge.rotatePassword();
            String nextPwd = "";
            try {
                JSONObject obj = new JSONObject(raw);
                if (obj.optBoolean("ok", false)) {
                    nextPwd = obj.optString("access_password", "");
                }
            } catch (Exception ignored) {
            }
            final String updated = nextPwd;
            mainHandler.post(() -> {
                if (!TextUtils.isEmpty(updated)) {
                    currentAccessPassword = updated;
                    renderSnapshot(currentSnapshot);
                    Toast.makeText(activity, "已更换连接密码", Toast.LENGTH_SHORT).show();
                } else {
                    Toast.makeText(activity, "更换密码失败，请确认服务已开启", Toast.LENGTH_SHORT).show();
                }
            });
        });
    }

    private void showInviteQrDialog() {
        if (TextUtils.isEmpty(currentInviteCode)) {
            Toast.makeText(activity, "暂无可用邀请链接", Toast.LENGTH_SHORT).show();
            return;
        }
        final String invite = currentInviteCode;
        bgExecutor.execute(() -> {
            Bitmap bmp = null;
            try {
                int size = 640;
                BitMatrix matrix = new QRCodeWriter().encode(invite, BarcodeFormat.QR_CODE, size, size);
                int[] pixels = new int[size * size];
                for (int y = 0; y < size; y++) {
                    int rowOffset = y * size;
                    for (int x = 0; x < size; x++) {
                        pixels[rowOffset + x] = matrix.get(x, y) ? 0xFF0F172A : 0xFFFFFFFF;
                    }
                }
                bmp = Bitmap.createBitmap(pixels, size, size, Bitmap.Config.ARGB_8888);
            } catch (Throwable ignored) {
            }
            final Bitmap qrBitmap = bmp;
            mainHandler.post(() -> {
                if (qrBitmap == null) {
                    Toast.makeText(activity, "生成二维码失败", Toast.LENGTH_SHORT).show();
                    return;
                }
                LinearLayout box = new LinearLayout(activity);
                box.setOrientation(LinearLayout.VERTICAL);
                box.setGravity(Gravity.CENTER_HORIZONTAL);
                box.setPadding(dp(20), dp(16), dp(20), dp(8));

                ImageView iv = new ImageView(activity);
                iv.setImageBitmap(qrBitmap);
                iv.setBackground(roundRect(0xFFFFFFFF, color(R.color.airbuddy_glass_rim_subtle), dp(12), dp(1)));
                iv.setPadding(dp(10), dp(10), dp(10), dp(10));
                box.addView(iv, new LinearLayout.LayoutParams(dp(230), dp(230)));

                TextView hint = new TextView(activity);
                hint.setText("在主控端使用 PiuLink 扫码或粘贴邀请链接即可直连");
                hint.setTextSize(12.5f);
                hint.setGravity(Gravity.CENTER);
                hint.setTextColor(color(R.color.piulink_text_secondary));
                LinearLayout.LayoutParams hLp = matchWrap();
                hLp.topMargin = dp(12);
                box.addView(hint, hLp);

                new AlertDialog.Builder(activity)
                        .setTitle("远程邀请二维码")
                        .setView(box)
                        .setPositiveButton("复制链接", (d, w) -> copyText("邀请链接", invite))
                        .setNegativeButton("关闭", null)
                        .show();
            });
        });
    }

    @Override
    protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        registerIfNeeded();
        refreshState();
    }

    @Override
    protected void onDetachedFromWindow() {
        super.onDetachedFromWindow();
        if (listenerRegistered) {
            PhoneHostService.removeStatusListener(statusListener);
            listenerRegistered = false;
        }
    }

    private void registerIfNeeded() {
        if (!listenerRegistered) {
            PhoneHostService.addStatusListener(statusListener);
            listenerRegistered = true;
        }
    }

    private void onSnapshotReceived(PhoneHostService.HostSnapshot snapshot) {
        mainHandler.post(() -> {
            renderSnapshot(snapshot);
            if (snapshot != null && snapshot.running) {
                refreshNativeExtrasAsync();
            }
        });
    }

    private void renderSnapshot(PhoneHostService.HostSnapshot snap) {
        this.currentSnapshot = snap;
        boolean running = snap != null && snap.running;
        boolean active = snap != null && snap.streaming;
        boolean hasProj = snap != null && snap.hasProjection;
        boolean accEnabled = PiuLinkHostInputService.isServiceEnabled(activity);
        String savedName = PhoneHostService.getSavedDeviceName(activity);
        int savedPort = PhoneHostService.getSavedBasePort(activity);

        syncingSwitches = true;
        hostSwitch.setChecked(running);
        syncingSwitches = false;

        int dotColor;
        if (active) {
            dotColor = 0xFF16A34A;
            statusLine.setText("正在被控 · " + formatAddress(snap));
        } else if (running) {
            dotColor = 0xFF2563EB;
            statusLine.setText("服务就绪 · " + formatAddress(snap));
        } else {
            dotColor = color(R.color.piulink_text_secondary);
            statusLine.setText("未开启");
        }
        statusDot.setBackground(circle(dotColor));

        networkOnlyLink.setVisibility(running ? GONE : VISIBLE);
        activeDetailsBox.setVisibility(running ? VISIBLE : GONE);
        if (running) {
            addressValue.setText(formatAddress(snap));
            passwordValue.setText(TextUtils.isEmpty(currentAccessPassword) ? "—" : currentAccessPassword);
            fingerprintValue.setText(shortFingerprint(snap.fingerprint));
        }

        boolean appPending = running && !TextUtils.isEmpty(currentPendingApproval);
        approvalBar.setVisibility(appPending ? VISIBLE : GONE);
        if (appPending) {
            approvalLabel.setText("来自 " + currentPendingApproval + " 的连接请求");
        }

        boolean pinPending = snap != null && snap.pinRequested;
        pinBar.setVisibility(pinPending ? VISIBLE : GONE);
        if (pinPending) {
            String who = !TextUtils.isEmpty(snap.pinClientInfo) ? snap.pinClientInfo : "新设备";
            pinLabel.setText("来自 " + who + " 的配对请求 · 输入 4 位 PIN");
        }

        setRowBadge(projectionBadge, hasProj ? "已授权" : "未授权", hasProj);
        setRowBadge(accessibilityBadge, accEnabled ? "已开启" : "未开启", accEnabled);

        peersBadge.setText(currentPairedCount + " 台  ›");
        peersBadge.setTextColor(color(R.color.piulink_text_secondary));

        configBadge.setText(savedName + " · :" + savedPort + "  ›");
        configBadge.setTextColor(color(R.color.piulink_text_secondary));
    }

    private void showConfigDialog() {
        LinearLayout form = new LinearLayout(activity);
        form.setOrientation(LinearLayout.VERTICAL);
        form.setPadding(dp(20), dp(14), dp(20), dp(4));

        EditText nameEdit = new EditText(activity);
        nameEdit.setHint("设备名称");
        nameEdit.setSingleLine(true);
        nameEdit.setText(PhoneHostService.getSavedDeviceName(activity));
        form.addView(nameEdit, matchWrap());

        EditText portEdit = new EditText(activity);
        portEdit.setHint("基础端口（默认 48989）");
        portEdit.setSingleLine(true);
        portEdit.setInputType(InputType.TYPE_CLASS_NUMBER);
        portEdit.setText(String.valueOf(PhoneHostService.getSavedBasePort(activity)));
        LinearLayout.LayoutParams pLp = matchWrap();
        pLp.topMargin = dp(10);
        form.addView(portEdit, pLp);

        new AlertDialog.Builder(activity)
                .setTitle("主机名称与端口")
                .setView(form)
                .setPositiveButton("保存", (d, w) -> {
                    String name = nameEdit.getText().toString().trim();
                    if (name.isEmpty()) name = Build.MODEL != null ? Build.MODEL : "Android";
                    int port = DEFAULT_PORT;
                    try {
                        int parsed = Integer.parseInt(portEdit.getText().toString().trim());
                        if (parsed >= 1024 && parsed <= 65500) port = parsed;
                    } catch (NumberFormatException ignored) {
                    }
                    PhoneHostService.saveConfig(activity, name, port);
                    Toast.makeText(activity, "已保存配置", Toast.LENGTH_SHORT).show();
                    renderSnapshot(currentSnapshot);
                })
                .setNegativeButton("取消", null)
                .show();
    }

    private void submitPin() {
        String pin = pinInput.getText().toString().trim();
        if (pin.length() != 4) {
            Toast.makeText(activity, "请输入 4 位数字 PIN", Toast.LENGTH_SHORT).show();
            return;
        }
        bgExecutor.execute(() -> {
            String raw = HostNativeBridge.submitPin(pin);
            mainHandler.post(() -> {
                pinInput.setText("");
                boolean ok = false;
                if (raw != null && !raw.isEmpty()) {
                    try {
                        ok = new JSONObject(raw).optBoolean("ok", false);
                    } catch (Exception ignored) {
                    }
                }
                Toast.makeText(activity, ok ? "已提交 PIN" : "PIN 提交失败", Toast.LENGTH_SHORT).show();
                refreshPeersAsync();
            });
        });
    }

    private void cancelPin() {
        bgExecutor.execute(() -> {
            HostNativeBridge.cancelPin();
            mainHandler.post(() -> {
                pinInput.setText("");
                Toast.makeText(activity, "已拒绝配对", Toast.LENGTH_SHORT).show();
            });
        });
    }

    private void refreshInviteAsync() {
        if (!HostNativeBridge.isLoaded()) return;
        bgExecutor.execute(() -> applyInviteJson(HostNativeBridge.updateInvite("status", "")));
    }

    private void updateInvite(String action) {
        if (!HostNativeBridge.isLoaded()) return;
        bgExecutor.execute(() -> {
            String raw = HostNativeBridge.updateInvite(action, "");
            applyInviteJson(raw);
            if ("enable".equals(action) || "rotate".equals(action)) {
                mainHandler.post(() -> Toast.makeText(activity,
                        "rotate".equals(action) ? "已更换邀请链接" : "已开启远程邀请",
                        Toast.LENGTH_SHORT).show());
            }
        });
    }

    private void applyInviteJson(String raw) {
        boolean enabled = false;
        String code = "";
        try {
            JSONObject obj = new JSONObject(raw);
            enabled = obj.optBoolean("enabled", false);
            code = obj.optString("inviteCode", "");
        } catch (Exception ignored) {
        }
        final boolean fe = enabled;
        final String fc = code;
        mainHandler.post(() -> {
            currentInviteEnabled = fe;
            currentInviteCode = fc;
            syncingSwitches = true;
            inviteSwitch.setChecked(fe);
            syncingSwitches = false;
            inviteSubtitle.setText(fe ? "已开启 · 外网主控端可扫码或粘贴链接直连" : "关闭 · 外网直连未开启");
            inviteActionsRow.setVisibility(fe && !fc.isEmpty() ? VISIBLE : GONE);
        });
    }

    private void refreshPeersAsync() {
        if (!HostNativeBridge.isLoaded()) return;
        bgExecutor.execute(() -> {
            String raw = HostNativeBridge.listPeers();
            mainHandler.post(() -> renderPeers(raw));
        });
    }

    private void renderPeers(String raw) {
        peersDrawer.removeAllViews();
        try {
            JSONObject root = new JSONObject(raw);
            JSONArray arr = root.optJSONArray("named_certs");
            if (arr == null || arr.length() == 0) {
                TextView empty = new TextView(activity);
                empty.setText("暂无已配对设备");
                empty.setTextSize(12.5f);
                empty.setTextColor(color(R.color.piulink_text_secondary));
                peersDrawer.addView(empty, matchWrap());
                return;
            }
            for (int i = 0; i < arr.length(); i++) {
                JSONObject item = arr.optJSONObject(i);
                if (item == null) continue;
                String name = item.optString("name", "已配对设备");
                String uuid = item.optString("uuid", "");
                LinearLayout row = new LinearLayout(activity);
                row.setOrientation(LinearLayout.HORIZONTAL);
                row.setGravity(Gravity.CENTER_VERTICAL);
                row.setPadding(0, dp(6), 0, dp(6));

                TextView label = new TextView(activity);
                label.setText(name);
                label.setTextSize(13.5f);
                label.setTextColor(color(R.color.piulink_text_primary));
                row.addView(label, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

                TextView del = new TextView(activity);
                del.setText("移除");
                del.setTextSize(12.5f);
                del.setTextColor(0xFFDC2626);
                del.setPadding(dp(10), dp(4), dp(2), dp(4));
                del.setOnClickListener(v -> bgExecutor.execute(() -> {
                    HostNativeBridge.removePeer(uuid);
                    refreshPeersAsync();
                }));
                row.addView(del, wrapContent());
                peersDrawer.addView(row, matchWrap());
            }
        } catch (Exception ignored) {
        }
    }

    private TextView addCopyableInfoRow(
            LinearLayout parent,
            String label,
            Runnable onCopy,
            String extraActionText,
            Runnable onExtraAction) {
        LinearLayout row = new LinearLayout(activity);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setPadding(0, dp(5), 0, dp(5));
        row.setOnClickListener(v -> onCopy.run());

        TextView k = new TextView(activity);
        k.setText(label);
        k.setTextSize(13);
        k.setTextColor(color(R.color.piulink_text_secondary));
        row.addView(k, new LinearLayout.LayoutParams(dp(78), ViewGroup.LayoutParams.WRAP_CONTENT));

        TextView v = new TextView(activity);
        v.setTextSize(13);
        v.setTypeface(Typeface.MONOSPACE);
        v.setTextColor(color(R.color.piulink_text_primary));
        v.setSingleLine(true);
        v.setEllipsize(TextUtils.TruncateAt.MIDDLE);
        row.addView(v, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        if (!TextUtils.isEmpty(extraActionText) && onExtraAction != null) {
            TextView extra = new TextView(activity);
            extra.setText(extraActionText);
            extra.setTextSize(12.5f);
            extra.setTextColor(color(R.color.piulink_text_secondary));
            extra.setPadding(dp(8), dp(2), dp(2), dp(2));
            extra.setOnClickListener(view -> onExtraAction.run());
            row.addView(extra, wrapContent());
        }

        TextView copy = new TextView(activity);
        copy.setText("复制");
        copy.setTextSize(12.5f);
        copy.setTextColor(color(R.color.piulink_blue));
        copy.setPadding(dp(10), dp(2), 0, dp(2));
        copy.setOnClickListener(view -> onCopy.run());
        row.addView(copy, wrapContent());

        parent.addView(row, matchWrap());
        return v;
    }

    private TextView addListRow(LinearLayout parent, String title, Runnable onClick) {
        LinearLayout row = new LinearLayout(activity);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setPadding(dp(16), dp(14), dp(16), dp(14));
        row.setOnClickListener(v -> onClick.run());
        FluidMotion.installPressSpring(row);

        TextView t = new TextView(activity);
        t.setText(title);
        t.setTextSize(14.5f);
        t.setTextColor(color(R.color.piulink_text_primary));
        row.addView(t, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        TextView badge = new TextView(activity);
        badge.setTextSize(13);
        badge.setGravity(Gravity.END | Gravity.CENTER_VERTICAL);
        row.addView(badge, wrapContent());

        parent.addView(row, matchWrap());
        return badge;
    }

    private void setRowBadge(TextView badge, String text, boolean ok) {
        badge.setText(text + "  ›");
        badge.setTextColor(ok ? 0xFF16A34A : color(R.color.piulink_text_secondary));
    }

    private TextView createPillButton(String text, boolean primary) {
        TextView btn = new TextView(activity);
        btn.setText(text);
        btn.setTextSize(13);
        btn.setTypeface(Typeface.DEFAULT_BOLD);
        btn.setGravity(Gravity.CENTER);
        btn.setTextColor(primary ? 0xFFFFFFFF : color(R.color.piulink_text_primary));
        btn.setBackground(roundRect(
                primary ? color(R.color.piulink_blue) : color(R.color.piulink_background),
                primary ? color(R.color.piulink_blue) : color(R.color.airbuddy_glass_rim_subtle),
                dp(10), dp(1)));
        FluidMotion.installPressSpring(btn);
        return btn;
    }

    private LinearLayout createCard() {
        LinearLayout card = new LinearLayout(activity);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setPadding(dp(16), dp(16), dp(16), dp(16));
        card.setBackground(roundRect(
                color(R.color.piulink_surface),
                color(R.color.airbuddy_glass_rim_subtle),
                dp(16), dp(1)));
        return card;
    }

    private View createDivider() {
        View v = new View(activity);
        v.setBackgroundColor(color(R.color.airbuddy_glass_rim_subtle));
        return v;
    }

    private LinearLayout.LayoutParams dividerParams(int leftMargin, int bottomMargin) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, Math.max(1, dp(1)));
        lp.leftMargin = leftMargin;
        lp.bottomMargin = bottomMargin;
        return lp;
    }

    private GradientDrawable roundRect(int fill, int stroke, int radius, int strokeW) {
        GradientDrawable d = new GradientDrawable();
        d.setColor(fill);
        d.setCornerRadius(radius);
        d.setStroke(strokeW, stroke);
        return d;
    }

    private GradientDrawable circle(int fill) {
        GradientDrawable d = new GradientDrawable();
        d.setShape(GradientDrawable.OVAL);
        d.setColor(fill);
        return d;
    }

    private void copyText(String label, String text) {
        if (TextUtils.isEmpty(text)) return;
        ClipboardManager cm = (ClipboardManager) activity.getSystemService(Context.CLIPBOARD_SERVICE);
        if (cm != null) {
            cm.setPrimaryClip(ClipData.newPlainText(label, text));
            Toast.makeText(activity, "已复制" + label, Toast.LENGTH_SHORT).show();
        }
    }

    private String formatAddress(PhoneHostService.HostSnapshot snap) {
        String ip = !TextUtils.isEmpty(currentLocalIp) ? currentLocalIp : "127.0.0.1";
        int port = (snap != null && snap.basePort > 0) ? snap.basePort : DEFAULT_PORT;
        return ip + ":" + port;
    }

    private static String shortFingerprint(String fp) {
        if (TextUtils.isEmpty(fp)) return "—";
        if (fp.length() <= 18) return fp;
        return fp.substring(0, 8) + " ··· " + fp.substring(fp.length() - 8);
    }

    private int color(int resId) { return ContextCompat.getColor(activity, resId); }
    private int dp(int value) { return Math.round(value * activity.getResources().getDisplayMetrics().density); }
    private static LinearLayout.LayoutParams matchWrap() {
        return new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
    }
    private static LinearLayout.LayoutParams wrapContent() {
        return new LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
    }
    private LinearLayout.LayoutParams cardMargin(int top) {
        LinearLayout.LayoutParams lp = matchWrap();
        lp.topMargin = top;
        return lp;
    }
}
