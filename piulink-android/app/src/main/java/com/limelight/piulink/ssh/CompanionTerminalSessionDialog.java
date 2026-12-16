package com.limelight.piulink.ssh;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Intent;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.text.TextUtils;
import android.view.Gravity;
import android.view.View;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.LinearLayout;
import android.widget.RadioButton;
import android.widget.RadioGroup;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;
import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.utils.TouchDialog;
import java.time.Instant;
import java.time.ZoneId;
import java.time.format.DateTimeFormatter;
import java.util.List;
import java.util.Locale;

/**
 * Session picker dialog for {@code piulink-terminal-v1} persistent remote terminals.
 * Supports creating standard/admin sessions, attaching to live sessions, opening remote desktop
 * windows, terminating live sessions, and viewing/deleting historical session transcripts.
 */
public final class CompanionTerminalSessionDialog {
    private static final DateTimeFormatter SHORT_TIME =
            DateTimeFormatter.ofPattern("MM-dd HH:mm", Locale.getDefault()).withZone(ZoneId.systemDefault());

    private final Activity activity;
    private final ComputerDetails computer;
    private final String host;
    private final float density;

    private CompanionTerminalProtocol.SessionListResponse data;
    private AlertDialog dialog;
    private LinearLayout liveContainer;
    private LinearLayout historyContainer;
    private RadioButton standardRadio;
    private RadioButton adminRadio;
    private CheckBox openWindowCheck;
    private Button createButton;
    private TextView statusBanner;
    private boolean busy;
    private boolean dismissed;

    private CompanionTerminalSessionDialog(Activity activity, ComputerDetails computer, String host,
                                           CompanionTerminalProtocol.SessionListResponse initial) {
        this.activity = activity;
        this.computer = computer;
        this.host = host;
        this.data = initial;
        this.density = activity.getResources().getDisplayMetrics().density;
    }

    public static void show(Activity activity, ComputerDetails computer, String host,
                            CompanionTerminalProtocol.SessionListResponse initial) {
        if (activity == null || activity.isFinishing() || activity.isDestroyed()) return;
        new CompanionTerminalSessionDialog(activity, computer, host, initial).display();
    }

    private int dp(int value) {
        return Math.round(value * density);
    }

    private void display() {
        ScrollView scroll = new ScrollView(activity);
        LinearLayout root = new LinearLayout(activity);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(dp(18), dp(10), dp(18), dp(14));
        scroll.addView(root);

        // Status banner for async feedback / errors
        statusBanner = new TextView(activity);
        statusBanner.setTextSize(13);
        statusBanner.setPadding(dp(10), dp(8), dp(10), dp(8));
        statusBanner.setVisibility(View.GONE);
        root.addView(statusBanner, marginParams(-1, -2, 0, 0, 0, dp(10)));

        // Top creation card
        LinearLayout createCard = makeCard(0x18FFFFFF);
        TextView createHeader = sectionTitle("新建远程终端");
        createCard.addView(createHeader);

        RadioGroup modeGroup = new RadioGroup(activity);
        modeGroup.setOrientation(RadioGroup.HORIZONTAL);
        standardRadio = new RadioButton(activity);
        standardRadio.setId(View.generateViewId());
        standardRadio.setText("标准模式");
        standardRadio.setChecked(true);
        adminRadio = new RadioButton(activity);
        adminRadio.setId(View.generateViewId());
        adminRadio.setText("管理员模式");
        adminRadio.setPadding(dp(16), 0, 0, 0);
        modeGroup.addView(standardRadio);
        modeGroup.addView(adminRadio);
        createCard.addView(modeGroup, marginParams(-1, -2, 0, dp(6), 0, dp(4)));

        openWindowCheck = new CheckBox(activity);
        openWindowCheck.setText("同步打开远端终端窗口");
        openWindowCheck.setChecked(true);
        createCard.addView(openWindowCheck, marginParams(-1, -2, 0, dp(2), 0, dp(8)));

        createButton = new Button(activity);
        createButton.setText("新建会话");
        createButton.setAllCaps(false);
        createButton.setBackgroundResource(R.drawable.bg_dialog_primary);
        createButton.setTextColor(activity.getResources().getColor(R.color.piulink_on_accent));
        createButton.setOnClickListener(v -> createSession());
        createCard.addView(createButton, new LinearLayout.LayoutParams(-1, -2));

        root.addView(createCard, marginParams(-1, -2, 0, 0, 0, dp(14)));

        // Live sessions section
        root.addView(sectionTitle("运行中会话"), marginParams(-1, -2, 0, 0, 0, dp(6)));
        liveContainer = new LinearLayout(activity);
        liveContainer.setOrientation(LinearLayout.VERTICAL);
        root.addView(liveContainer, marginParams(-1, -2, 0, 0, 0, dp(14)));

        // History sessions section
        root.addView(sectionTitle("历史会话"), marginParams(-1, -2, 0, 0, 0, dp(6)));
        historyContainer = new LinearLayout(activity);
        historyContainer.setOrientation(LinearLayout.VERTICAL);
        root.addView(historyContainer, new LinearLayout.LayoutParams(-1, -2));

        String titleText = computer != null && !TextUtils.isEmpty(computer.name)
                ? "远程终端 · " + computer.name
                : "远程终端";

        dialog = new TouchDialog(activity)
                .setTitle(titleText)
                .setView(scroll)
                .setNeutralButton("刷新", null)
                .setNegativeButton("关闭", null)
                .create();
        dialog.setOnShowListener(d -> {
            Button refresh = dialog.getButton(AlertDialog.BUTTON_NEUTRAL);
            if (refresh != null) {
                refresh.setOnClickListener(v -> refreshSessions());
            }
        });
        dialog.setOnDismissListener(d -> dismissed = true);
        renderData();
        dialog.show();
    }

    private void renderData() {
        if (data == null) return;
        adminRadio.setEnabled(data.supportsAdmin);
        if (!data.supportsAdmin) {
            standardRadio.setChecked(true);
            adminRadio.setText("管理员模式（此主机不支持）");
        } else {
            adminRadio.setText("管理员模式");
        }

        liveContainer.removeAllViews();
        List<CompanionTerminalProtocol.SessionInfo> live = data.liveSessions();
        if (live.isEmpty()) {
            liveContainer.addView(emptyHint("暂无运行中的终端会话"));
        } else {
            for (CompanionTerminalProtocol.SessionInfo session : live) {
                liveContainer.addView(buildLiveCard(session), marginParams(-1, -2, 0, 0, 0, dp(8)));
            }
        }

        historyContainer.removeAllViews();
        List<CompanionTerminalProtocol.SessionInfo> history = data.historySessions();
        if (history.isEmpty()) {
            historyContainer.addView(emptyHint("暂无历史会话记录"));
        } else {
            for (CompanionTerminalProtocol.SessionInfo session : history) {
                historyContainer.addView(buildHistoryCard(session), marginParams(-1, -2, 0, 0, 0, dp(8)));
            }
        }
    }

    private View buildLiveCard(CompanionTerminalProtocol.SessionInfo session) {
        LinearLayout card = makeCard(0x14FFFFFF);

        LinearLayout header = new LinearLayout(activity);
        header.setOrientation(LinearLayout.HORIZONTAL);
        header.setGravity(Gravity.CENTER_VERTICAL);

        TextView idView = new TextView(activity);
        idView.setText("#" + session.shortId);
        idView.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
        idView.setTextSize(14);
        header.addView(idView);

        header.addView(modeBadgeView(session), marginParams(-2, -2, dp(8), 0, dp(8), 0));

        TextView titleView = new TextView(activity);
        titleView.setText(session.displayTitle());
        titleView.setTextSize(14);
        titleView.setSingleLine(true);
        titleView.setEllipsize(TextUtils.TruncateAt.END);
        header.addView(titleView, new LinearLayout.LayoutParams(0, -2, 1f));
        card.addView(header);

        StringBuilder meta = new StringBuilder();
        String when = formatTime(session.lastActiveAtUtc.isEmpty() ? session.createdAtUtc : session.lastActiveAtUtc);
        if (!when.isEmpty()) meta.append(when);
        if (session.attachedClients > 0) {
            if (meta.length() > 0) meta.append(" · ");
            meta.append(session.attachedClients).append(" 端已连接");
        }
        if (session.localWindowOpen) {
            if (meta.length() > 0) meta.append(" · ");
            meta.append("远端窗口已打开");
        }
        if (meta.length() > 0) {
            TextView metaView = new TextView(activity);
            metaView.setText(meta.toString());
            metaView.setTextSize(12);
            metaView.setAlpha(0.75f);
            card.addView(metaView, marginParams(-1, -2, 0, dp(4), 0, 0));
        }

        String preview = CompanionTerminalProtocol.stripAnsi(session.preview).trim();
        if (!preview.isEmpty()) {
            TextView previewView = new TextView(activity);
            previewView.setText(preview);
            previewView.setTypeface(Typeface.MONOSPACE);
            previewView.setTextSize(12);
            previewView.setMaxLines(2);
            previewView.setEllipsize(TextUtils.TruncateAt.END);
            previewView.setAlpha(0.85f);
            card.addView(previewView, marginParams(-1, -2, 0, dp(6), 0, 0));
        }

        card.setOnClickListener(v -> launchSession(session));

        LinearLayout actions = new LinearLayout(activity);
        actions.setOrientation(LinearLayout.HORIZONTAL);

        Button attachBtn = smallActionButton("继续连接", v -> launchSession(session));
        Button windowBtn = smallActionButton("远端窗口", v -> openRemoteWindow(session));
        Button stopBtn = smallActionButton("结束", v -> confirmDelete(session, false));
        actions.addView(attachBtn, new LinearLayout.LayoutParams(0, -2, 1f));
        actions.addView(windowBtn, marginParams(0, -2, dp(6), 0, dp(6), 0, 1f));
        actions.addView(stopBtn, new LinearLayout.LayoutParams(0, -2, 1f));
        card.addView(actions, marginParams(-1, -2, 0, dp(8), 0, 0));

        return card;
    }

    private View buildHistoryCard(CompanionTerminalProtocol.SessionInfo session) {
        LinearLayout card = makeCard(0x0EFFFFFF);

        LinearLayout header = new LinearLayout(activity);
        header.setOrientation(LinearLayout.HORIZONTAL);
        header.setGravity(Gravity.CENTER_VERTICAL);

        TextView idView = new TextView(activity);
        idView.setText("#" + session.shortId);
        idView.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
        idView.setTextSize(14);
        header.addView(idView);

        header.addView(modeBadgeView(session), marginParams(-2, -2, dp(8), 0, dp(8), 0));

        TextView titleView = new TextView(activity);
        titleView.setText(session.displayTitle());
        titleView.setTextSize(14);
        titleView.setSingleLine(true);
        titleView.setEllipsize(TextUtils.TruncateAt.END);
        header.addView(titleView, new LinearLayout.LayoutParams(0, -2, 1f));
        card.addView(header);

        StringBuilder meta = new StringBuilder();
        if (session.exitCode != null) {
            meta.append("退出码 ").append(session.exitCode);
        } else {
            meta.append("已结束");
        }
        String when = formatTime(session.lastActiveAtUtc.isEmpty() ? session.createdAtUtc : session.lastActiveAtUtc);
        if (!when.isEmpty()) meta.append(" · ").append(when);
        TextView metaView = new TextView(activity);
        metaView.setText(meta.toString());
        metaView.setTextSize(12);
        metaView.setAlpha(0.75f);
        card.addView(metaView, marginParams(-1, -2, 0, dp(4), 0, 0));

        card.setOnClickListener(v -> viewTranscript(session));

        LinearLayout actions = new LinearLayout(activity);
        actions.setOrientation(LinearLayout.HORIZONTAL);
        Button viewBtn = smallActionButton("查看记录", v -> viewTranscript(session));
        Button deleteBtn = smallActionButton("删除", v -> confirmDelete(session, true));
        actions.addView(viewBtn, new LinearLayout.LayoutParams(0, -2, 1f));
        actions.addView(deleteBtn, marginParams(0, -2, dp(6), 0, 0, 0, 1f));
        card.addView(actions, marginParams(-1, -2, 0, dp(8), 0, 0));

        return card;
    }

    private void createSession() {
        if (busy) return;
        String mode = adminRadio.isChecked() ? "admin" : "standard";
        boolean openWindow = openWindowCheck.isChecked();
        setBusy(true, "admin".equals(mode)
                ? "正在请求管理员终端，请在电脑上确认 UAC 提示…"
                : "正在创建远程终端会话…");
        new Thread(() -> {
            try {
                CompanionTerminalProtocol.SessionInfo created = CompanionTerminalClient.createSession(
                        activity, host, computer, mode, null, null, 80, 24, openWindow);
                runUi(() -> {
                    setBusy(false, null);
                    launchSession(created);
                });
            } catch (Exception error) {
                runUi(() -> setBusy(false, error.getMessage() != null ? error.getMessage() : "创建会话失败"));
            }
        }, "PiuLink Terminal Create").start();
    }

    private void refreshSessions() {
        if (busy) return;
        setBusy(true, "正在刷新会话列表…");
        new Thread(() -> {
            try {
                CompanionTerminalProtocol.SessionListResponse latest =
                        CompanionTerminalClient.listSessions(activity, host, computer);
                runUi(() -> {
                    data = latest;
                    setBusy(false, null);
                    renderData();
                });
            } catch (Exception error) {
                runUi(() -> setBusy(false, "刷新失败：" + (error.getMessage() != null ? error.getMessage() : error.getClass().getSimpleName())));
            }
        }, "PiuLink Terminal Refresh").start();
    }

    private void openRemoteWindow(CompanionTerminalProtocol.SessionInfo session) {
        if (busy) return;
        setBusy(true, "正在电脑端打开终端窗口 #" + session.shortId + "…");
        new Thread(() -> {
            try {
                CompanionTerminalClient.openLocalWindow(
                        activity, host, computer != null ? computer.uuid : null, computer, session.id);
                runUi(() -> {
                    setBusy(false, null);
                    Toast.makeText(activity, "已在远端电脑打开终端窗口 #" + session.shortId, Toast.LENGTH_SHORT).show();
                    refreshSessions();
                });
            } catch (Exception error) {
                runUi(() -> setBusy(false, "打开远端窗口失败：" + (error.getMessage() != null ? error.getMessage() : "请重试")));
            }
        }, "PiuLink Terminal Window").start();
    }

    private void confirmDelete(CompanionTerminalProtocol.SessionInfo session, boolean removeHistory) {
        if (busy) return;
        String title = removeHistory ? "删除历史会话" : "结束运行中会话";
        String msg = removeHistory
                ? "确定要删除历史会话 #" + session.shortId + " 的记录吗？"
                : "确定要结束远端会话 #" + session.shortId + " 吗？该终端内正在运行的进程将被终止。";
        new TouchDialog(activity)
                .setTitle(title)
                .setMessage(msg)
                .setPositiveButton(removeHistory ? "删除" : "结束", (d, w) -> deleteSession(session, removeHistory))
                .setNegativeButton(android.R.string.cancel, null)
                .show();
    }

    private void deleteSession(CompanionTerminalProtocol.SessionInfo session, boolean removeHistory) {
        if (dismissed) return;
        setBusy(true, removeHistory ? "正在删除历史记录…" : "正在结束会话 #" + session.shortId + "…");
        new Thread(() -> {
            try {
                CompanionTerminalClient.deleteSession(activity, host, computer, session.id, removeHistory);
                CompanionTerminalProtocol.SessionListResponse latest =
                        CompanionTerminalClient.listSessions(activity, host, computer);
                runUi(() -> {
                    data = latest;
                    setBusy(false, null);
                    renderData();
                });
            } catch (Exception error) {
                runUi(() -> setBusy(false, "操作失败：" + (error.getMessage() != null ? error.getMessage() : "请重试")));
            }
        }, "PiuLink Terminal Delete").start();
    }

    private void viewTranscript(CompanionTerminalProtocol.SessionInfo session) {
        if (busy) return;
        setBusy(true, "正在读取会话 #" + session.shortId + " 记录…");
        new Thread(() -> {
            try {
                CompanionTerminalProtocol.TranscriptResponse transcript =
                        CompanionTerminalClient.getTranscript(activity, host, computer, session.id);
                String text = CompanionTerminalProtocol.stripAnsi(transcript.decodeUtf8());
                runUi(() -> {
                    setBusy(false, null);
                    showTranscriptDialog(session, text);
                });
            } catch (Exception error) {
                runUi(() -> setBusy(false, "读取历史记录失败：" + (error.getMessage() != null ? error.getMessage() : "请重试")));
            }
        }, "PiuLink Terminal Transcript").start();
    }

    private void showTranscriptDialog(CompanionTerminalProtocol.SessionInfo session, String content) {
        ScrollView scroll = new ScrollView(activity);
        TextView view = new TextView(activity);
        view.setTypeface(Typeface.MONOSPACE);
        view.setTextSize(12);
        view.setTextIsSelectable(true);
        view.setPadding(dp(16), dp(12), dp(16), dp(12));
        view.setText(content.isEmpty() ? "（无输出内容）" : content);
        scroll.addView(view);
        new TouchDialog(activity)
                .setTitle("#" + session.shortId + " [" + session.modeBadge() + "] 历史记录")
                .setView(scroll)
                .setPositiveButton("关闭", null)
                .setNeutralButton("删除记录", (d, w) -> confirmDelete(session, true))
                .show();
    }

    private void launchSession(CompanionTerminalProtocol.SessionInfo session) {
        if (!isUiCallbackActive()) return;
        dismissed = true;
        if (dialog != null && dialog.isShowing()) {
            dialog.dismiss();
        }
        Intent intent = new Intent(activity, TerminalActivity.class)
                .putExtra(TerminalActivity.EXTRA_COMPANION_HOST, host)
                .putExtra(TerminalActivity.EXTRA_COMPANION_SESSION_ID, session.id)
                .putExtra(TerminalActivity.EXTRA_COMPANION_SESSION_SHORT_ID, session.shortId)
                .putExtra(TerminalActivity.EXTRA_COMPANION_SESSION_MODE, session.mode)
                .putExtra(TerminalActivity.EXTRA_COMPANION_SESSION_TITLE, session.displayTitle());
        if (computer != null && computer.uuid != null) {
            intent.putExtra(TerminalActivity.EXTRA_COMPANION_UNIQUE_ID, computer.uuid);
        }
        activity.startActivity(intent);
    }

    private void setBusy(boolean isBusy, String bannerMessage) {
        busy = isBusy;
        if (createButton != null) createButton.setEnabled(!isBusy);
        if (statusBanner != null) {
            if (bannerMessage == null || bannerMessage.isEmpty()) {
                statusBanner.setVisibility(View.GONE);
            } else {
                statusBanner.setText(bannerMessage);
                statusBanner.setVisibility(View.VISIBLE);
            }
        }
    }

    private void runUi(Runnable action) {
        activity.runOnUiThread(() -> {
            if (!isUiCallbackActive()) return;
            action.run();
        });
    }

    private boolean isUiCallbackActive() {
        return shouldRunUiCallback(dismissed, activity.isFinishing(), activity.isDestroyed(),
                dialog != null && dialog.isShowing());
    }

    static boolean shouldRunUiCallback(boolean dismissed, boolean activityFinishing,
                                       boolean activityDestroyed, boolean dialogShowing) {
        return !dismissed && !activityFinishing && !activityDestroyed && dialogShowing;
    }

    private LinearLayout makeCard(int bgColor) {
        LinearLayout card = new LinearLayout(activity);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setPadding(dp(12), dp(10), dp(12), dp(10));
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(bgColor);
        bg.setCornerRadius(dp(10));
        card.setBackground(bg);
        return card;
    }

    private TextView sectionTitle(String text) {
        TextView tv = new TextView(activity);
        tv.setText(text);
        tv.setTextSize(15);
        tv.setTypeface(null, Typeface.BOLD);
        return tv;
    }

    private TextView emptyHint(String text) {
        TextView tv = new TextView(activity);
        tv.setText(text);
        tv.setTextSize(13);
        tv.setAlpha(0.65f);
        tv.setPadding(dp(4), dp(6), dp(4), dp(6));
        return tv;
    }

    private TextView modeBadgeView(CompanionTerminalProtocol.SessionInfo session) {
        TextView badge = new TextView(activity);
        badge.setText(session.modeBadge());
        badge.setTextSize(11);
        badge.setTypeface(null, Typeface.BOLD);
        badge.setPadding(dp(6), dp(2), dp(6), dp(2));
        badge.setTextColor(0xFFFFFFFF);
        GradientDrawable bg = new GradientDrawable();
        bg.setCornerRadius(dp(6));
        bg.setColor(session.isAdmin() ? 0xFFD97706 : 0xFF2563EB);
        badge.setBackground(bg);
        return badge;
    }

    private Button smallActionButton(String label, View.OnClickListener listener) {
        Button btn = new Button(activity);
        btn.setText(label);
        btn.setAllCaps(false);
        btn.setTextSize(12);
        btn.setMinHeight(0);
        btn.setMinimumHeight(dp(36));
        btn.setPadding(dp(8), dp(4), dp(8), dp(4));
        btn.setOnClickListener(listener);
        return btn;
    }

    private static LinearLayout.LayoutParams marginParams(int w, int h, int l, int t, int r, int b) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(w, h);
        lp.setMargins(l, t, r, b);
        return lp;
    }

    private static LinearLayout.LayoutParams marginParams(int w, int h, int l, int t, int r, int b, float weight) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(w, h, weight);
        lp.setMargins(l, t, r, b);
        return lp;
    }

    private static String formatTime(String isoUtc) {
        if (isoUtc == null || isoUtc.isEmpty()) return "";
        try {
            return SHORT_TIME.format(Instant.parse(isoUtc));
        } catch (Exception ignored) {
            return isoUtc;
        }
    }
}
