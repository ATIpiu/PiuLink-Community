package com.limelight.preferences;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Context;
import android.content.SharedPreferences;
import android.net.Uri;
import android.preference.PreferenceManager;
import android.text.InputType;
import android.view.Gravity;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.Toast;

import com.limelight.R;
import com.limelight.computers.HostInvite;

import java.util.List;

/**
 * Dialog and summary helpers for configuring multiple P2P rendezvous servers.
 */
public final class RendezvousServersDialog {
    private RendezvousServersDialog() {}

    public static String shortSummary(Context context) {
        List<String> servers = HostInvite.getConfiguredServers(context);
        return context.getString(R.string.summary_rendezvous_servers_count, servers.size());
    }

    public static String summary(Context context) {
        List<String> servers = HostInvite.getConfiguredServers(context);
        StringBuilder hosts = new StringBuilder();
        for (int i = 0; i < servers.size(); i++) {
            if (i > 0) hosts.append(", ");
            Uri parsed = Uri.parse(servers.get(i));
            String authority = parsed.getAuthority();
            hosts.append(authority != null ? authority : servers.get(i));
        }
        return context.getString(R.string.summary_rendezvous_servers_detail, servers.size(), hosts.toString());
    }

    public static void show(Activity activity, Runnable onChanged) {
        if (activity == null || activity.isFinishing()) {
            return;
        }
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(activity);
        List<String> current = HostInvite.getConfiguredServers(activity);
        StringBuilder initialText = new StringBuilder();
        for (int i = 0; i < current.size(); i++) {
            if (i > 0) initialText.append('\n');
            initialText.append(current.get(i));
        }

        final EditText input = new EditText(activity);
        input.setInputType(InputType.TYPE_CLASS_TEXT
                | InputType.TYPE_TEXT_FLAG_MULTI_LINE
                | InputType.TYPE_TEXT_VARIATION_URI);
        input.setMinLines(3);
        input.setMaxLines(6);
        input.setGravity(Gravity.TOP | Gravity.START);
        input.setHorizontallyScrolling(false);
        input.setHint(HostInvite.DEFAULT_RENDEZVOUS_SERVERS);
        input.setText(initialText.toString());
        input.setSelection(input.getText().length());

        int pad = Math.round(20 * activity.getResources().getDisplayMetrics().density);
        FrameLayout container = new FrameLayout(activity);
        container.setPadding(pad, pad / 2, pad, 0);
        container.addView(input);

        new AlertDialog.Builder(activity)
                .setTitle(R.string.title_rendezvous_servers)
                .setMessage(R.string.dialog_message_rendezvous_servers)
                .setView(container)
                .setPositiveButton(android.R.string.ok, (dialog, which) -> {
                    String raw = input.getText().toString().trim();
                    if (raw.isEmpty()) {
                        prefs.edit().remove(HostInvite.PREF_RENDEZVOUS_SERVERS).apply();
                        Toast.makeText(activity, R.string.toast_rendezvous_servers_reset, Toast.LENGTH_SHORT).show();
                        if (onChanged != null) onChanged.run();
                        return;
                    }
                    List<String> parsed = HostInvite.parseServerListStrict(raw);
                    if (parsed.isEmpty()) {
                        Toast.makeText(activity, R.string.toast_rendezvous_servers_invalid, Toast.LENGTH_LONG).show();
                        return;
                    }
                    StringBuilder normalized = new StringBuilder();
                    for (int i = 0; i < parsed.size(); i++) {
                        if (i > 0) normalized.append('\n');
                        normalized.append(parsed.get(i));
                    }
                    prefs.edit().putString(HostInvite.PREF_RENDEZVOUS_SERVERS, normalized.toString()).apply();
                    Toast.makeText(activity,
                            activity.getString(R.string.toast_rendezvous_servers_saved, parsed.size()),
                            Toast.LENGTH_SHORT).show();
                    if (onChanged != null) onChanged.run();
                })
                .setNeutralButton(R.string.button_reset_default, (dialog, which) -> {
                    prefs.edit().remove(HostInvite.PREF_RENDEZVOUS_SERVERS).apply();
                    Toast.makeText(activity, R.string.toast_rendezvous_servers_reset, Toast.LENGTH_SHORT).show();
                    if (onChanged != null) onChanged.run();
                })
                .setNegativeButton(android.R.string.cancel, null)
                .show();
    }
}
