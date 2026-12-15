package com.limelight.preferences;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Context;
import android.text.InputType;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.Toast;

import com.limelight.R;
import com.limelight.computers.ComputerDatabaseManager;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.piulink.DeviceRemarks;

import java.util.ArrayList;
import java.util.List;

/**
 * Shared dialog helper for configuring per-host lock-screen auto-unlock credentials.
 */
public final class AutoUnlockDialog {
    private AutoUnlockDialog() {}

    public static List<ComputerDetails> pairedHosts(Context context) {
        List<ComputerDetails> result = new ArrayList<>();
        if (context == null) {
            return result;
        }
        ComputerDatabaseManager db = new ComputerDatabaseManager(context);
        for (ComputerDetails details : db.getAllComputers()) {
            if (details != null && details.uuid != null && !details.uuid.isEmpty() && details.serverCert != null) {
                result.add(details);
            }
        }
        return result;
    }

    public static String summary(Context context) {
        List<ComputerDetails> hosts = pairedHosts(context);
        if (hosts.isEmpty()) {
            return context.getString(R.string.settings_auto_unlock_summary_no_hosts);
        }
        int configured = 0;
        for (ComputerDetails host : hosts) {
            if (UnlockCredentialStore.has(context, host.uuid, host.serverCert)) {
                configured++;
            }
        }
        if (configured == 0) {
            return context.getString(R.string.settings_auto_unlock_summary_unset);
        }
        return context.getString(R.string.settings_auto_unlock_summary_configured, configured, hosts.size());
    }

    public static String shortSummary(Context context) {
        List<ComputerDetails> hosts = pairedHosts(context);
        if (hosts.isEmpty()) {
            return context.getString(R.string.settings_auto_unlock_status_unset);
        }
        int configured = 0;
        for (ComputerDetails host : hosts) {
            if (UnlockCredentialStore.has(context, host.uuid, host.serverCert)) {
                configured++;
            }
        }
        if (configured == 0) {
            return context.getString(R.string.settings_auto_unlock_status_unset);
        }
        if (hosts.size() == 1) {
            return context.getString(R.string.settings_auto_unlock_status_saved);
        }
        return configured + "/" + hosts.size() + " " + context.getString(R.string.settings_auto_unlock_status_saved);
    }

    public static void showForSavedHosts(Activity activity, Runnable onChanged) {
        if (activity == null || activity.isFinishing()) {
            return;
        }
        List<ComputerDetails> hosts = pairedHosts(activity);
        if (hosts.isEmpty()) {
            Toast.makeText(activity, R.string.settings_auto_unlock_no_hosts, Toast.LENGTH_SHORT).show();
            return;
        }
        if (hosts.size() == 1) {
            show(activity, hosts.get(0), onChanged);
            return;
        }
        CharSequence[] items = new CharSequence[hosts.size()];
        for (int i = 0; i < hosts.size(); i++) {
            ComputerDetails host = hosts.get(i);
            boolean hasSaved = UnlockCredentialStore.has(activity, host.uuid, host.serverCert);
            String name = DeviceRemarks.displayName(activity, host);
            String status = activity.getString(hasSaved
                    ? R.string.settings_auto_unlock_status_saved
                    : R.string.settings_auto_unlock_status_unset);
            items[i] = name + " · " + status;
        }
        new AlertDialog.Builder(activity)
                .setTitle(R.string.settings_auto_unlock_choose_host)
                .setItems(items, (dialog, which) -> show(activity, hosts.get(which), onChanged))
                .setNegativeButton(android.R.string.cancel, null)
                .show();
    }

    public static void show(Activity activity, ComputerDetails details, Runnable onChanged) {
        if (activity == null || activity.isFinishing() || details == null || details.uuid == null) {
            return;
        }
        final boolean hasSaved = UnlockCredentialStore.has(activity, details.uuid, details.serverCert);
        final EditText input = new EditText(activity);
        input.setSingleLine(true);
        input.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        input.setHint(hasSaved ? R.string.pcview_auto_unlock_hint_saved : R.string.pcview_auto_unlock_hint_empty);
        int pad = Math.round(20 * activity.getResources().getDisplayMetrics().density);
        FrameLayout container = new FrameLayout(activity);
        container.setPadding(pad, pad / 2, pad, 0);
        container.addView(input);

        String hostName = DeviceRemarks.displayName(activity, details);
        String title = hostName != null && !hostName.isEmpty()
                ? hostName + " · " + activity.getString(R.string.pcview_menu_auto_unlock)
                : activity.getString(R.string.pcview_menu_auto_unlock);

        AlertDialog.Builder builder = new AlertDialog.Builder(activity)
                .setTitle(title)
                .setMessage(hasSaved ? R.string.pcview_auto_unlock_desc_saved : R.string.pcview_auto_unlock_desc_empty)
                .setView(container)
                .setPositiveButton(android.R.string.ok, (d, w) -> {
                    String value = input.getText().toString();
                    if (UnlockCredentialStore.isValidCredential(value)) {
                        boolean ok = UnlockCredentialStore.save(activity, details.uuid, details.serverCert, value);
                        Toast.makeText(activity, ok ? R.string.pcview_auto_unlock_saved : R.string.pcview_auto_unlock_save_failed,
                                Toast.LENGTH_SHORT).show();
                        if (ok && onChanged != null) {
                            onChanged.run();
                        }
                    } else {
                        Toast.makeText(activity, R.string.pcview_auto_unlock_hint_empty, Toast.LENGTH_SHORT).show();
                    }
                })
                .setNegativeButton(android.R.string.cancel, null);
        if (hasSaved) {
            builder.setNeutralButton(R.string.pcview_auto_unlock_clear, (d, w) -> {
                UnlockCredentialStore.clear(activity, details.uuid);
                Toast.makeText(activity, R.string.pcview_auto_unlock_cleared, Toast.LENGTH_SHORT).show();
                if (onChanged != null) {
                    onChanged.run();
                }
            });
        }
        builder.show();
    }
}
