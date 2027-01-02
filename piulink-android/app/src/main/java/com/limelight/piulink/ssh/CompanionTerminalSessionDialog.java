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
import androidx.core.content.ContextCompat;
import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.piulink.DeviceRemarks;
import com.limelight.utils.TouchDialog;
import com.limelight.utils.UiHelper;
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
        statusBanner.setTextColor(ContextCompat.getColor(activity, R.color.piulink_text_primary));
        statusBanner.setPadding(dp(10), dp(8), dp(10), dp(8));
        statusBanner.setVisibility(View.GONE);
        root.addView(statusBanner, marginParams(-1, -2, 0, 0, 0, dp(10)));

        // Top creation card
        LinearLayout createCard = makeCard();
        TextView createHeader = sectionTitle(activity.getString(R.string.terminal_new_header));
        createCard.addView(createHeader);

        int primaryText = ContextCompat.getColor(activity, R.color.piulink_text_primary);
        RadioGroup modeGroup = new RadioGroup(activity);
        modeGroup.setOrientation(RadioGroup.HORIZONTAL);
        standardRadio = new RadioButton(activity);
        standardRadio.setId(View.generateViewId());
        standardRadio.setText(R.string.terminal_mode_standard_full);
        standardRadio.setTextColor(primaryText);
        standardRadio.setChecked(true);
        adminRadio = new RadioButton(activity);
        adminRadio.setId(View.generateViewId());
        adminRadio.setText(R.string.terminal_mode_admin_full);
        adminRadio.setTextColor(primaryText);
        adminRadio.setPadding(dp(16), 0, 0, 0);
        modeGroup.addView(standardRadio);
        modeGroup.addView(adminRadio);
        createCard.addView(modeGroup, marginParams(-1, -2, 0, dp(6), 0, dp(4)));

        openWindowCheck = new CheckBox(activity);
        openWindowCheck.setText(R.string.terminal_sync_open_window);
        openWindowCheck.setTextColor(primaryText);
        openWindowCheck.setChecked(true);
        createCard.addView(openWindowCheck, marginParams(-1, -2, 0, dp(2), 0, dp(8)));

        createButton = new Button(activity);
        createButton.setText(R.string.terminal_new_session);
        createButton.setAllCaps(false);
        createButton.setBackgroundResource(R.drawable.bg_dialog_primary);
        createButton.setTextColor(ContextCompat.getColor(activity, R.color.piulink_on_accent));
        createButton.setOnClickListener(v -> createSession());
        createCard.addView(createButton, new LinearLayout.LayoutParams(-1, -2));

        root.addView(createCard, marginParams(-1, -2, 0, 0, 0, dp(14)));

        // Live sessions section
        root.addView(sectionTitle(activity.getString(R.string.terminal_live_sessions)), marginParams(-1, -2, 0, 0, 0, dp(6)));
        liveContainer = new LinearLayout(activity);
        liveContainer.setOrientation(LinearLayout.VERTICAL);
        root.addView(liveContainer, marginParams(-1, -2, 0, 0, 0, dp(14)));

        // History sessions section
        root.addView(sectionTitle(activity.getString(R.string.terminal_history_sessions)), marginParams(-1, -2, 0, 0, 0, dp(6)));
        historyContainer = new LinearLayout(activity);
        historyContainer.setOrientation(LinearLayout.VERTICAL);
        root.addView(historyContainer, new LinearLayout.LayoutParams(-1, -2));

        String hostDisplay = computer != null ? DeviceRemarks.displayName(activity, computer) : "";
        String titleText = !TextUtils.isEmpty(hostDisplay)
                ? activity.getString(R.string.terminal_dialog_title_host, hostDisplay)
                : activity.getString(R.string.terminal_dialog_title);

        dialog = new TouchDialog(activity)
                .setTitle(titleText)
                .setView(scroll)
                .setNeutralButton(R.string.terminal_refresh, null)
                .setNegativeButton(R.string.terminal_close, null)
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
            adminRadio.setText(R.string.terminal_mode_admin_unsupported);
        } else {
            adminRadio.setText(R.string.terminal_mode_admin_full);
        }

        liveContainer.removeAllViews();
        List<CompanionTerminalProtocol.SessionInfo> live = data.liveSessions();
        if (live.isEmpty()) {
            liveContainer.addView(emptyHint(activity.getString(R.string.terminal_empty_live)));
        } else {
            for (CompanionTerminalProtocol.SessionInfo session : live) {
                liveContainer.addView(buildLiveCard(session), marginParams(-1, -2, 0, 0, 0, dp(8)));
            }
        }

        historyContainer.removeAllViews();
        List<CompanionTerminalProtocol.SessionInfo> history = data.historySessions();
        if (history.isEmpty()) {
            historyContainer.addView(emptyHint(activity.getString(R.string.terminal_empty_history)));
        } else {
            for (CompanionTerminalProtocol.SessionInfo session : history) {
                historyContainer.addView(buildHistoryCard(session), marginParams(-1, -2, 0, 0, 0, dp(8)));
            }
        }
    }

    private String localizedModeBadge(CompanionTerminalProtocol.SessionInfo session) {
        return activity.getString(session.isAdmin()
                ? R.string.terminal_mode_admin
                : R.string.terminal_mode_standard);
    }

    private View buildLiveCard(CompanionTerminalProtocol.SessionInfo session) {
        LinearLayout card = makeCard();

        LinearLayout header = new LinearLayout(activity);
        header.setOrientation(LinearLayout.HORIZONTAL);
        header.setGravity(Gravity.CENTER_VERTICAL);

        int primaryText = ContextCompat.getColor(activity, R.color.piulink_text_primary);
        int secondaryText = ContextCompat.getColor(activity, R.color.piulink_text_secondary);

        TextView idView = new TextView(activity);
        idView.setText("#" + session.shortId);
        idView.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
        idView.setTextSize(14);
        idView.setTextColor(primaryText);
        header.addView(idView);

        header.addView(modeBadgeView(session), marginParams(-2, -2, dp(8), 0, dp(8), 0));

        TextView titleView = new TextView(activity);
        titleView.setText(session.displayTitle());
        titleView.setTextSize(14);
        titleView.setTextColor(primaryText);
        titleView.setSingleLine(true);
        titleView.setEllipsize(TextUtils.TruncateAt.END);
        header.addView(titleView, new LinearLayout.LayoutParams(0, -2, 1f));
        card.addView(header);

        StringBuilder meta = new StringBuilder();
        String when = formatTime(session.lastActiveAtUtc.isEmpty() ? session.createdAtUtc : session.lastActiveAtUtc);
        if (!when.isEmpty()) meta.append(when);
        if (session.attachedClients > 0) {
            if (meta.length() > 0) meta.append(" · ");
            meta.append(activity.getString(R.string.terminal_clients_attached, session.attachedClients));
        }
        if (session.localWindowOpen) {
            if (meta.length() > 0) meta.append(" · ");
            meta.append(activity.getString(R.string.terminal_remote_window_open));
        }
        if (meta.length() > 0) {
            TextView metaView = new TextView(activity);
            metaView.setText(meta.toString());
            metaView.setTextSize(12);
            metaView.setTextColor(secondaryText);
            card.addView(metaView, marginParams(-1, -2, 0, dp(4), 0, 0));
        }

        String preview = CompanionTerminalProtocol.stripAnsi(session.preview).trim();
        if (!preview.isEmpty()) {
            TextView previewView = new TextView(activity);
            previewView.setText(preview);
            previewView.setTypeface(Typeface.MONOSPACE);
            previewView.setTextSize(12);
            previewView.setTextColor(primaryText);
            previewView.setMaxLines(2);
            previewView.setEllipsize(TextUtils.TruncateAt.END);
            previewView.setAlpha(0.85f);
            card.addView(previewView, marginParams(-1, -2, 0, dp(6), 0, 0));
        }

        card.setOnClickListener(v -> launchSession(session));

        LinearLayout actions = new LinearLayout(activity);
        actions.setOrientation(LinearLayout.HORIZONTAL);

        Button attachBtn = smallActionButton(activity.getString(R.string.terminal_action_attach), v -> launchSession(session));
        Button windowBtn = smallActionButton(activity.getString(R.string.terminal_remote_window), v -> openRemoteWindow(session));
        Button stopBtn = smallActionButton(activity.getString(R.string.terminal_action_end), v -> confirmDelete(session, false));
        actions.addView(attachBtn, new LinearLayout.LayoutParams(0, -2, 1f));
        actions.addView(windowBtn, marginParams(0, -2, dp(6), 0, dp(6), 0, 1f));
        actions.addView(stopBtn, new LinearLayout.LayoutParams(0, -2, 1f));
        card.addView(actions, marginParams(-1, -2, 0, dp(8), 0, 0));

        return card;
    }

    private View buildHistoryCard(CompanionTerminalProtocol.SessionInfo session) {
        LinearLayout card = makeCard();

        LinearLayout header = new LinearLayout(activity);
        header.setOrientation(LinearLayout.HORIZONTAL);
        header.setGravity(Gravity.CENTER_VERTICAL);

        int primaryText = ContextCompat.getColor(activity, R.color.piulink_text_primary);
        int secondaryText = ContextCompat.getColor(activity, R.color.piulink_text_secondary);

        TextView idView = new TextView(activity);
        idView.setText("#" + session.shortId);
        idView.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
        idView.setTextSize(14);
        idView.setTextColor(primaryText);
        header.addView(idView);

        header.addView(modeBadgeView(session), marginParams(-2, -2, dp(8), 0, dp(8), 0));

        TextView titleView = new TextView(activity);
        titleView.setText(session.displayTitle());
        titleView.setTextSize(14);
        titleView.setTextColor(primaryText);
        titleView.setSingleLine(true);
        titleView.setEllipsize(TextUtils.TruncateAt.END);
        header.addView(titleView, new LinearLayout.LayoutParams(0, -2, 1f));
        card.addView(header);

        StringBuilder meta = new StringBuilder();
        if (session.exitCode != null) {
            meta.append(activity.getString(R.string.terminal_exit_code_label, session.exitCode));
        } else {
            meta.append(activity.getString(R.string.terminal_ended_label));
        }
        String when = formatTime(session.lastActiveAtUtc.isEmpty() ? session.createdAtUtc : session.lastActiveAtUtc);
        if (!when.isEmpty()) meta.append(" · ").append(when);
        TextView metaView = new TextView(activity);
        metaView.setText(meta.toString());
        metaView.setTextSize(12);
        metaView.setTextColor(secondaryText);
        card.addView(metaView, marginParams(-1, -2, 0, dp(4), 0, 0));

        card.setOnClickListener(v -> viewTranscript(session));

        LinearLayout actions = new LinearLayout(activity);
        actions.setOrientation(LinearLayout.HORIZONTAL);
        Button viewBtn = smallActionButton(activity.getString(R.string.terminal_action_view_log), v -> viewTranscript(session));
        Button deleteBtn = smallActionButton(activity.getString(R.string.terminal_action_delete), v -> confirmDelete(session, true));
        actions.addView(viewBtn, new LinearLayout.LayoutParams(0, -2, 1f));
        actions.addView(deleteBtn, marginParams(0, -2, dp(6), 0, 0, 0, 1f));
        card.addView(actions, marginParams(-1, -2, 0, dp(8), 0, 0));

        return card;
    }

    private void createSession() {
        if (busy) return;
        String mode = adminRadio.isChecked() ? "admin" : "standard";
        boolean openWindow = openWindowCheck.isChecked();
        setBusy(true, activity.getString("admin".equals(mode)
                ? R.string.terminal_creating_admin
                : R.string.terminal_creating_standard));
        new Thread(() -> {
            try {
                CompanionTerminalProtocol.SessionInfo created = CompanionTerminalClient.createSession(
                        activity, host, computer, mode, null, null, 80, 24, openWindow);
                runUi(() -> {
                    setBusy(false, null);
                    launchSession(created);
                });
            } catch (Exception error) {
                runUi(() -> setBusy(false, error.getMessage() != null
                        ? error.getMessage()
                        : activity.getString(R.string.terminal_create_failed)));
            }
        }, "PiuLink Terminal Create").start();
    }

    private void refreshSessions() {
        if (busy) return;
        setBusy(true, activity.getString(R.string.terminal_refreshing));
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
                String detail = error.getMessage() != null ? error.getMessage() : error.getClass().getSimpleName();
                runUi(() -> setBusy(false, activity.getString(R.string.terminal_refresh_failed, detail)));
            }
        }, "PiuLink Terminal Refresh").start();
    }

    private void openRemoteWindow(CompanionTerminalProtocol.SessionInfo session) {
        if (busy) return;
        setBusy(true, activity.getString(R.string.terminal_opening_window_id, session.shortId));
        new Thread(() -> {
            try {
                CompanionTerminalClient.openLocalWindow(
                        activity, host, computer != null ? computer.uuid : null, computer, session.id);
                runUi(() -> {
                    setBusy(false, null);
                    Toast.makeText(activity, activity.getString(R.string.terminal_opened_remote_window, session.shortId), Toast.LENGTH_SHORT).show();
                    refreshSessions();
                });
            } catch (Exception error) {
                String detail = error.getMessage() != null ? error.getMessage() : activity.getString(R.string.terminal_please_retry);
                runUi(() -> setBusy(false, activity.getString(R.string.terminal_open_remote_window_failed, detail)));
            }
        }, "PiuLink Terminal Window").start();
    }

    private void confirmDelete(CompanionTerminalProtocol.SessionInfo session, boolean removeHistory) {
        if (busy) return;
        String title = activity.getString(removeHistory
                ? R.string.terminal_confirm_delete_history_title
                : R.string.terminal_confirm_end_live_title);
        String msg = activity.getString(removeHistory
                ? R.string.terminal_confirm_delete_history_msg
                : R.string.terminal_confirm_end_live_msg, session.shortId);
        new TouchDialog(activity)
                .setTitle(title)
                .setMessage(msg)
                .setPositiveButton(removeHistory ? R.string.terminal_action_delete : R.string.terminal_action_end,
                        (d, w) -> deleteSession(session, removeHistory))
                .setNegativeButton(android.R.string.cancel, null)
                .show();
    }

    private void deleteSession(CompanionTerminalProtocol.SessionInfo session, boolean removeHistory) {
        if (dismissed) return;
        setBusy(true, removeHistory
                ? activity.getString(R.string.terminal_deleting_history)
                : activity.getString(R.string.terminal_ending_session, session.shortId));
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
                String detail = error.getMessage() != null ? error.getMessage() : activity.getString(R.string.terminal_please_retry);
                runUi(() -> setBusy(false, activity.getString(R.string.terminal_action_failed, detail)));
            }
        }, "PiuLink Terminal Delete").start();
    }

    private void viewTranscript(CompanionTerminalProtocol.SessionInfo session) {
        if (busy) return;
        setBusy(true, activity.getString(R.string.terminal_reading_transcript, session.shortId));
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
                String detail = error.getMessage() != null ? error.getMessage() : activity.getString(R.string.terminal_please_retry);
                runUi(() -> setBusy(false, activity.getString(R.string.terminal_read_transcript_failed, detail)));
            }
        }, "PiuLink Terminal Transcript").start();
    }

    private void showTranscriptDialog(CompanionTerminalProtocol.SessionInfo session, String content) {
        ScrollView scroll = new ScrollView(activity);
        TextView view = new TextView(activity);
        view.setTypeface(Typeface.MONOSPACE);
        view.setTextSize(12);
        view.setTextColor(ContextCompat.getColor(activity, R.color.piulink_text_primary));
        view.setTextIsSelectable(true);
        view.setPadding(dp(16), dp(12), dp(16), dp(12));
        view.setText(content.isEmpty() ? activity.getString(R.string.terminal_transcript_empty) : content);
        scroll.addView(view);
        new TouchDialog(activity)
                .setTitle(activity.getString(R.string.terminal_transcript_title,
                        session.shortId, localizedModeBadge(session)))
                .setView(scroll)
                .setPositiveButton(R.string.terminal_close, null)
                .setNeutralButton(R.string.terminal_action_delete_log, (d, w) -> confirmDelete(session, true))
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

    private LinearLayout makeCard() {
        LinearLayout card = new LinearLayout(activity);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setPadding(dp(12), dp(10), dp(12), dp(10));
        GradientDrawable bg = new GradientDrawable();
        boolean dark = UiHelper.isDarkThemeResolved(activity);
        bg.setColor(dark
                ? 0x16FFFFFF
                : ContextCompat.getColor(activity, R.color.piulink_surface_secondary));
        bg.setStroke(Math.max(1, dp(1)), ContextCompat.getColor(activity, R.color.piulink_divider));
        bg.setCornerRadius(dp(10));
        card.setBackground(bg);
        return card;
    }

    private TextView sectionTitle(String text) {
        TextView tv = new TextView(activity);
        tv.setText(text);
        tv.setTextSize(15);
        tv.setTextColor(ContextCompat.getColor(activity, R.color.piulink_text_primary));
        tv.setTypeface(null, Typeface.BOLD);
        return tv;
    }

    private TextView emptyHint(String text) {
        TextView tv = new TextView(activity);
        tv.setText(text);
        tv.setTextSize(13);
        tv.setTextColor(ContextCompat.getColor(activity, R.color.piulink_text_secondary));
        tv.setPadding(dp(4), dp(6), dp(4), dp(6));
        return tv;
    }

    private TextView modeBadgeView(CompanionTerminalProtocol.SessionInfo session) {
        TextView badge = new TextView(activity);
        badge.setText(localizedModeBadge(session));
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
        btn.setTextColor(ContextCompat.getColor(activity, R.color.piulink_text_primary));
        btn.setBackgroundResource(R.drawable.bg_dialog_choice);
        btn.setMinHeight(0);
        btn.setMinimumHeight(dp(36));
        btn.setPadding(dp(8), dp(4), dp(8), dp(4));
        btn.setStateListAnimator(null);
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
