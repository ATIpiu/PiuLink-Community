package com.limelight.preferences;

import androidx.core.content.ContextCompat;

import java.net.Inet4Address;
import java.net.InetAddress;
import java.net.InterfaceAddress;
import java.net.NetworkInterface;
import java.net.URI;
import java.net.URISyntaxException;
import java.util.Collections;

import com.limelight.utils.NetHelper;
import com.limelight.computers.ComputerManagerService;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.utils.Dialog;
import com.limelight.utils.ServerHelper;
import com.limelight.utils.ReminderNotifications;
import com.limelight.utils.TailscaleLauncher;
import com.limelight.utils.UiHelper;

import com.limelight.utils.ThemedActivity;
import android.app.Service;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.ServiceConnection;
import android.os.Bundle;
import android.os.IBinder;
import android.view.KeyEvent;
import android.view.View;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.TextView;
import android.widget.Toast;

public class AddComputerManually extends ThemedActivity {
    public static final String EXTRA_EXPECTED_HOST = "labs.atipiu.piulink.EXPECTED_HOST";
    public static final String EXTRA_AUTO_ADD_HOST = "labs.atipiu.piulink.AUTO_ADD_HOST";
    public static final String EXTRA_REMEMBER_PASSWORD = "labs.atipiu.piulink.REMEMBER_PASSWORD";
    public static final String EXTRA_AUTO_ADD_PASSWORD = "labs.atipiu.piulink.AUTO_ADD_PASSWORD";
    public static final String EXTRA_ROUTE_HOST = "labs.atipiu.piulink.ROUTE_HOST";
    public static final String EXTRA_ROUTE_KEY = "labs.atipiu.piulink.ROUTE_KEY";
    private TextView hostText;
    private TextView addressError;
    private TextView passwordHelp;
    private android.widget.EditText connectionPassword;
    private ComputerManagerService.ComputerManagerBinder managerBinder;
    private Thread addThread;
    private android.os.CancellationSignal accessCancellation;
    private Thread passwordThread;
    private android.os.CancellationSignal passwordCancellation;
    private com.limelight.piulink.HostApprovalDialog approvalDialog;
    private int approvalSessionId;
    private int wrongPasswordAttempts;
    private ReminderNotifications.Progress progress;
    private boolean serviceBound;
    private boolean visible;
    private final java.util.ArrayDeque<Runnable> pendingApprovalUi = new java.util.ArrayDeque<>();
    private final android.os.Handler approvalHandler = new android.os.Handler(android.os.Looper.getMainLooper());
    private final Runnable expireStoppedApproval = () -> {
        if (!visible) cancelAdd();
    };

    private void dispatchApproval(Runnable task) {
        runOnUiThread(() -> {
            if (isFinishing() || isDestroyed()) return;
            if (visible) task.run();
            else if (addThread != null || passwordThread != null) pendingApprovalUi.addLast(task);
        });
    }
    private String autoAddHost;
    private URI pendingAddress;
    private String pendingHostId;
    private boolean forcePunch;
    private boolean pendingOwnerApproval;
    private String confirmedPin;
    private View requestOwnerButton;
    private final ServiceConnection serviceConnection = new ServiceConnection() {
        public void onServiceConnected(ComponentName name, IBinder binder) {
            managerBinder = (ComputerManagerService.ComputerManagerBinder) binder;
            startSavedRoute();
            startPendingAdd();
        }

        public void onServiceDisconnected(ComponentName name) {
            managerBinder = null;
            cancelAdd();
            if (visible && !isFinishing()) showAddressError(R.string.error_manager_not_running);
        }
    };

    private boolean isWrongSubnetSiteLocalAddress(String address) {
        try {
            InetAddress targetAddress = InetAddress.getByName(address);
            if (!(targetAddress instanceof Inet4Address) || !targetAddress.isSiteLocalAddress()) {
                return false;
            }

            // We have a site-local address. Look for a matching local interface.
            for (NetworkInterface iface : Collections.list(NetworkInterface.getNetworkInterfaces())) {
                for (InterfaceAddress addr : iface.getInterfaceAddresses()) {
                    if (!(addr.getAddress() instanceof Inet4Address) || !addr.getAddress().isSiteLocalAddress()) {
                        // Skip non-site-local or non-IPv4 addresses
                        continue;
                    }

                    byte[] localBytes = addr.getAddress().getAddress();
                    // Android Emulator SLIRP NAT (10.0.2.0/24) transparently bridges to the host LAN.
                    if (localBytes.length == 4 && (localBytes[0] & 0xff) == 10
                            && (localBytes[1] & 0xff) == 0 && (localBytes[2] & 0xff) == 2) {
                        return false;
                    }
                    if (matchesPrefix(targetAddress.getAddress(), localBytes,
                            addr.getNetworkPrefixLength())) {
                        return false;
                    }
                }
            }

            // Couldn't find a matching interface
            return true;
        } catch (Exception e) {
            // Catch all exceptions because some broken Android devices
            // will throw an NPE from inside getNetworkInterfaces().
            LimeLog.warning("AddComputerManually.isAddressLocalInterface failed: "
                    + e.getClass().getSimpleName() + ": " + e.getMessage());
            return false;
        }
    }

    static boolean matchesPrefix(byte[] left, byte[] right, int bits) {
        if (left.length != right.length || bits < 0 || bits > left.length * 8) return false;
        for (int i = 0; bits > 0; i++, bits -= 8) {
            int mask = 0xff << (8 - Math.min(8, bits));
            if (((left[i] ^ right[i]) & mask) != 0) return false;
        }
        return true;
    }

    static URI parseRawUserInputToUri(String raw) {
        // Chinese keyboards may insert an ideographic stop or full-width port separator.
        String value = raw.trim().replace('。', '.').replace('．', '.').replace('｡', '.').replace('：', ':');
        if (value.regionMatches(true, 0, "http://", 0, 7)) {
            value = value.substring(7);
            if (value.endsWith("/")) value = value.substring(0, value.length() - 1);
        }
        if (value.isEmpty() || value.contains("/") || value.contains("?") || value.contains("#") || value.contains("@")) return null;
        // A bare IPv6 literal has no port. A custom port requires brackets.
        if (!value.startsWith("[") && value.indexOf(':') != value.lastIndexOf(':')) value = "[" + value + "]";
        if (value.endsWith(":")) return null;
        try {
            URI uri = new URI("moonlight://" + value);
            int port = uri.getPort();
            return uri.getHost() != null && (port == -1 || (port >= 1 && port <= 65535)) ? uri : null;
        } catch (URISyntaxException invalid) {
            return null;
        }
    }

    private void submitAddress(String raw) {
        submitAddress(raw, false);
    }

    private void submitAddress(String raw, boolean punch) {
        submitAddress(raw, punch, null);
    }

    private void submitAddress(String raw, boolean punch, String expectedHostId) {
        submitAddress(raw, punch, expectedHostId, false);
    }

    private void submitAddress(String raw, boolean punch, String expectedHostId, boolean askOwner) {
        submitAddress(raw, punch, expectedHostId, askOwner, false);
    }

    private void submitAddress(String raw, boolean punch, String expectedHostId, boolean askOwner, boolean networkChosen) {
        if (pendingAddress != null || addThread != null) return;
        URI presentation = com.limelight.computers.HostInvite.parsePresentation(raw.trim());
        if (presentation != null) {
            try {
                Intent browser = new Intent(Intent.ACTION_VIEW, android.net.Uri.parse(presentation.toString()));
                browser.addCategory(Intent.CATEGORY_BROWSABLE);
                startActivity(browser);
                hostText.setText("");
            } catch (android.content.ActivityNotFoundException unavailable) {
                showAddressError(R.string.no_presentation_browser);
            }
            return;
        }
        URI parsed = com.limelight.computers.HostInvite.parseUri(raw.trim());
        if (parsed == null && !punch) parsed = parseRawUserInputToUri(raw);
        if (parsed == null) {
            showAddressError(invalidAddressErrorRes(raw));
            hostText.requestFocus();
            return;
        }
        if (!networkChosen && "https".equals(parsed.getScheme()) && com.limelight.piulink.InviteVpnChoice.offer(this,
                () -> submitAddress(raw, punch, expectedHostId, askOwner, true))) return;
        showAddressError(0);
        pendingAddress = parsed;
        pendingOwnerApproval = askOwner;
        pendingHostId = expectedHostId;
        forcePunch = punch;
        final int sessionId = ++approvalSessionId;
        String initialStatus = getString("https".equals(parsed.getScheme()) ? R.string.invite_finding : R.string.msg_add_pc);
        String initialHost = resolveHostLabel(managerBinder, parsed, expectedHostId);
        String initialFp = resolveFingerprint(parsed, expectedHostId, confirmedPin);
        showConnectingDialog(sessionId, initialHost, initialFp, initialStatus);
        progress = ReminderNotifications.progress(this, R.string.title_add_pc, getText(R.string.title_add_pc),
                initialStatus, this::cancelAdd);
        startPendingAdd();
    }

    private void startPendingAdd() {
        if (!visible || managerBinder == null || pendingAddress == null || addThread != null) return;
        URI address = pendingAddress;
        boolean punch = forcePunch;
        String expectedHostId = pendingHostId != null ? pendingHostId : getIntent().getStringExtra(EXTRA_EXPECTED_HOST);
        pendingAddress = null;
        String supplied = connectionPassword.getText().length() == 0 ? null : connectionPassword.getText().toString();
        boolean askOwner = pendingOwnerApproval || supplied == null;
        String pin = confirmedPin;
        ComputerManagerService.ComputerManagerBinder binder = managerBinder;
        final int sessionId = approvalSessionId;
        wrongPasswordAttempts = 0;
        var cancellation = new android.os.CancellationSignal();
        accessCancellation = cancellation;
        boolean invite = "https".equals(address.getScheme());
        String effectiveFingerprint = resolveFingerprint(address, expectedHostId, pin);
        String hostLabel = resolveHostLabel(binder, address, expectedHostId);
        if (!invite && askOwner && effectiveFingerprint != null) {
            dismissProgress();
            showUnifiedApprovalDialog(sessionId, binder, address, punch, expectedHostId, pin, hostLabel, effectiveFingerprint);
        } else {
            String initialStatus = getString(invite ? R.string.invite_finding : R.string.msg_add_pc);
            showConnectingDialog(sessionId, hostLabel, effectiveFingerprint, initialStatus);
        }
        addThread = new Thread(() -> {
            Thread request = Thread.currentThread();
            java.util.concurrent.atomic.AtomicReference<String> connectedId = new java.util.concurrent.atomic.AtomicReference<>(expectedHostId);
            int result;
            ConnectionAttempt attempt = new ConnectionAttempt(invite ? punch ? "p2p" : "signal" : "host");
            try {
                result = addPc(binder, address, punch, expectedHostId, askOwner ? null : supplied, askOwner, pin, connectedId, cancellation, attempt,
                        askOwner ? () -> dispatchApproval(() -> {
                            if (sessionId != approvalSessionId || addThread != request || !visible || isFinishing()) return;
                            dismissProgress();
                            showUnifiedApprovalDialog(sessionId, binder, address, punch, expectedHostId, pin, hostLabel, effectiveFingerprint);
                        }) : null);
            } catch (com.limelight.piulink.access.DeviceAccessFlow.ConfirmHost first) {
                dispatchApproval(() -> {
                    if (sessionId != approvalSessionId || addThread != request || !visible || isFinishing()) return;
                    addThread = null;
                    accessCancellation = null;
                    dismissProgress();
                    dismissApprovalDialog();
                    new com.limelight.utils.TouchDialog(this).setTitle(R.string.device_host_identity)
                        .setMessage(getString(R.string.device_verify_host,
                                com.limelight.piulink.access.DeviceAccessFlow.shortFingerprint(first.fingerprint)))
                        .setNegativeButton(android.R.string.cancel, null).setPositiveButton(R.string.device_match, (dlg, w) -> {
                            String currentInput = hostText.getText().toString();
                            URI currentParsed = com.limelight.computers.HostInvite.parseUri(currentInput.trim());
                            if (currentParsed == null && !punch) currentParsed = parseRawUserInputToUri(currentInput);
                            if (!address.equals(currentParsed)) return;
                            confirmedPin = first.fingerprint;
                            boolean hasPrefilledPassword = connectionPassword.getText() != null
                                    && connectionPassword.getText().length() > 0;
                            submitAddress(currentInput, punch, expectedHostId, !hasPrefilledPassword);
                        }).show();
                });
                return;
            } catch (InterruptedException cancelled) {
                return;
            } catch (IllegalArgumentException invalid) {
                attempt.reason = "invalid";
                result = R.string.addpc_invalid_address;
            } catch (RuntimeException unavailable) {
                attempt.reason = com.limelight.DiagnosticReport.connectionReason(unavailable);
                result = R.string.addpc_fail;
            }
            if (result != R.string.addpc_success && !showsPasswordPrompt(result) &&
                    !request.isInterrupted() && !cancellation.isCanceled()) {
                com.limelight.DiagnosticReport.connection(this, attempt.stage, attempt.reason, 0);
            }
            final int message = result;
            dispatchApproval(() -> {
                if (sessionId != approvalSessionId || addThread != request || !visible || isFinishing()) return;
                addThread = null;
                accessCancellation = null;
                dismissProgress();
                if (message == R.string.addpc_success) {
                    completeAddSuccess(connectedId.get(), message, askOwner ? null : supplied);
                } else if (message == R.string.device_owner_declined) {
                    cancelPasswordAttemptOnly();
                    dismissApprovalDialog();
                    Toast.makeText(this, R.string.device_owner_declined, Toast.LENGTH_LONG).show();
                } else if (showsPasswordPrompt(message)) {
                    showUnifiedApprovalDialog(sessionId, binder, address, punch, expectedHostId, pin, hostLabel, effectiveFingerprint);
                    if (approvalDialog != null) approvalDialog.setWaitingForOwner(false);
                    if (message == R.string.device_access_password_wrong && approvalDialog != null) {
                        wrongPasswordAttempts++;
                        if (wrongPasswordAttempts >= com.limelight.piulink.access.DeviceAccessFlow.MAX_PASSWORD_ATTEMPTS) {
                            cancelAdd();
                            Toast.makeText(this, R.string.device_approval_password_exhausted, Toast.LENGTH_LONG).show();
                        } else {
                            int remaining = com.limelight.piulink.access.DeviceAccessFlow.MAX_PASSWORD_ATTEMPTS - wrongPasswordAttempts;
                            approvalDialog.showPasswordError(getString(R.string.device_approval_password_retry, remaining), true);
                        }
                    }
                } else if (message == R.string.invite_punch_failed_entry_open ||
                        message == R.string.invite_punch_failed_entry_unknown ||
                        message == R.string.invite_tunnel_host_unreachable) {
                    cancelPasswordAttemptOnly();
                    dismissApprovalDialog();
                    new com.limelight.utils.TouchDialog(this)
                            .setTitle(R.string.conn_error_title)
                            .setMessage(message)
                            .setNeutralButton(R.string.diag_upload, (dialog, which) ->
                                    startActivity(new Intent(this, LogActivity.class)))
                            .setPositiveButton(android.R.string.ok, null)
                            .show();
                } else if (expectedHostId != null && getIntent().hasExtra(EXTRA_ROUTE_HOST)) {
                    cancelPasswordAttemptOnly();
                    dismissApprovalDialog();
                    Dialog.displayDialog(this, R.string.conn_error_title, formatAddErrorMessage(message, attempt), () -> {
                        if (visible && managerBinder != null && !isFinishing()) {
                            ConnectionRoutePicker.show(this, managerBinder, expectedHostId, this::connectRoute);
                        }
                    });
                } else {
                    cancelPasswordAttemptOnly();
                    dismissApprovalDialog();
                    Dialog.displayDialog(this, R.string.conn_error_title, formatAddErrorMessage(message, attempt), false);
                }
            });
        }, "PiuLink add computer");
        addThread.start();
    }

    private void showConnectingDialog(int sessionId, String hostLabel, String fingerprint, String statusMessage) {
        if (!visible || isFinishing() || isDestroyed() || sessionId != approvalSessionId) return;
        com.limelight.piulink.HostApprovalDialog.Listener cancelOnly = new com.limelight.piulink.HostApprovalDialog.Listener() {
            @Override
            public void onSubmitPassword(String password) {
                // Not reachable while in connecting mode.
            }

            @Override
            public void onCancel() {
                if (sessionId == approvalSessionId) {
                    cancelAdd();
                }
            }
        };
        if (approvalDialog != null && approvalDialog.isShowing()) {
            approvalDialog.updateHost(hostLabel, fingerprint);
            approvalDialog.setConnectingMode(true, statusMessage);
            approvalDialog.setListener(cancelOnly);
            return;
        }
        approvalDialog = com.limelight.piulink.HostApprovalDialog.showConnecting(
                this,
                hostLabel,
                fingerprint,
                statusMessage,
                cancelOnly);
    }

    private void showUnifiedApprovalDialog(int sessionId, ComputerManagerService.ComputerManagerBinder binder,
                                           URI address, boolean punch, String expectedHostId, String pin,
                                           String hostLabel, String fingerprint) {
        if (!visible || isFinishing() || isDestroyed() || sessionId != approvalSessionId) return;
        com.limelight.piulink.HostApprovalDialog.Listener listener = new com.limelight.piulink.HostApprovalDialog.Listener() {
            @Override
            public void onSubmitPassword(String password) {
                submitApprovalPassword(sessionId, binder, address, punch, expectedHostId, pin, password);
            }

            @Override
            public void onCancel() {
                if (sessionId == approvalSessionId) {
                    cancelAdd();
                }
            }
        };
        if (approvalDialog != null && approvalDialog.isShowing()) {
            approvalDialog.updateHost(hostLabel, fingerprint);
            approvalDialog.setListener(listener);
            approvalDialog.setConnectingMode(false, null);
            return;
        }
        approvalDialog = com.limelight.piulink.HostApprovalDialog.show(
                this,
                hostLabel,
                fingerprint,
                listener);
    }

    private void submitApprovalPassword(int sessionId, ComputerManagerService.ComputerManagerBinder binder,
                                        URI address, boolean punch, String expectedHostId, String pin,
                                        String password) {
        if (sessionId != approvalSessionId || !visible || isFinishing() || binder == null) return;
        // Keep addThread / accessCancellation alive so Host confirmation remains active in parallel.
        cancelPasswordAttemptOnly();
        if (approvalDialog != null) {
            approvalDialog.setPasswordBusy(true);
        }
        final android.os.CancellationSignal pwdCancel = new android.os.CancellationSignal();
        passwordCancellation = pwdCancel;
        boolean invite = "https".equals(address.getScheme());
        Thread thread = new Thread(() -> {
            Thread current = Thread.currentThread();
            java.util.concurrent.atomic.AtomicReference<String> pwdConnectedId =
                    new java.util.concurrent.atomic.AtomicReference<>(expectedHostId);
            ConnectionAttempt attempt = new ConnectionAttempt(invite ? (punch ? "p2p" : "signal") : "host");
            int result;
            try {
                result = addPc(binder, address, punch, expectedHostId, password, false, pin, pwdConnectedId, pwdCancel, attempt, null);
            } catch (com.limelight.piulink.access.DeviceAccessFlow.ConfirmHost ignored) {
                result = R.string.device_access_unavailable;
            } catch (InterruptedException cancelled) {
                return;
            } catch (IllegalArgumentException invalid) {
                result = R.string.addpc_invalid_address;
            } catch (RuntimeException unavailable) {
                result = R.string.addpc_fail;
            }
            final int message = result;
            dispatchApproval(() -> {
                if (sessionId != approvalSessionId || passwordThread != current || !visible || isFinishing()) return;
                passwordThread = null;
                passwordCancellation = null;
                if (message == R.string.addpc_success) {
                    completeAddSuccess(pwdConnectedId.get(), message, password);
                } else if (message == R.string.device_access_password_wrong) {
                    wrongPasswordAttempts++;
                    if (wrongPasswordAttempts >= com.limelight.piulink.access.DeviceAccessFlow.MAX_PASSWORD_ATTEMPTS) {
                        cancelAdd();
                        Toast.makeText(this, R.string.device_approval_password_exhausted, Toast.LENGTH_LONG).show();
                    } else if (approvalDialog != null && approvalDialog.isShowing()) {
                        int remaining = com.limelight.piulink.access.DeviceAccessFlow.MAX_PASSWORD_ATTEMPTS - wrongPasswordAttempts;
                        approvalDialog.showPasswordError(getString(R.string.device_approval_password_retry, remaining), true);
                    }
                } else if (message == R.string.device_owner_declined) {
                    cancelAdd();
                    Toast.makeText(this, R.string.device_owner_declined, Toast.LENGTH_LONG).show();
                } else if (approvalDialog != null && approvalDialog.isShowing()) {
                    approvalDialog.showPasswordError(formatAddErrorMessage(message, attempt), false);
                }
            });
        }, "PiuLink password check");
        passwordThread = thread;
        thread.start();
    }

    private void completeAddSuccess(String connectedId, int message, String password) {
        if (connectedId != null && !connectedId.isEmpty() && password != null && !password.isEmpty()
                && getIntent().getBooleanExtra(EXTRA_REMEMBER_PASSWORD, false)
                && password.equals(getIntent().getStringExtra(EXTRA_AUTO_ADD_PASSWORD))) {
            com.limelight.piulink.access.RememberedPasswordStore.save(this, connectedId, password);
        }
        getIntent().removeExtra(EXTRA_AUTO_ADD_PASSWORD);
        getIntent().removeExtra(EXTRA_REMEMBER_PASSWORD);
        cancelAdd();
        if (connectedId != null) setResult(RESULT_OK, new Intent().putExtra(EXTRA_ROUTE_HOST, connectedId));
        else {
            setResult(RESULT_OK);
            Toast.makeText(this, message, Toast.LENGTH_LONG).show();
        }
        finish();
    }

    private String resolveFingerprint(URI address, String expectedHostId, String pin) {
        if (pin != null && !pin.isEmpty()) return pin;
        if (address != null && "https".equals(address.getScheme())) {
            String fragment = address.getRawFragment();
            if (fragment != null) {
                String[] parts = fragment.split("\\.");
                if (parts.length >= 3 && parts[2].matches("[A-F0-9]{64}")) {
                    return parts[2];
                }
            }
            try {
                String uuid = com.limelight.computers.HostInvite.deviceId(address.toString());
                String saved = com.limelight.piulink.access.DeviceAccessFlow.pinnedKey(this, uuid);
                if (saved != null && !saved.isEmpty()) return saved;
            } catch (IllegalArgumentException invalid) {
                LimeLog.warning("AddComputerManually ignored invalid host invite id: " + invalid.getMessage());
            }
        }
        if (expectedHostId != null && !expectedHostId.isEmpty()) {
            return com.limelight.piulink.access.DeviceAccessFlow.pinnedKey(this, expectedHostId);
        }
        return null;
    }

    private static int invalidAddressErrorRes(String raw) {
        String trimmed = raw == null ? "" : raw.trim().replace('：', ':');
        if (trimmed.isEmpty()) {
            return R.string.connect_input_empty;
        }
        if (!trimmed.startsWith("http://") && !trimmed.startsWith("https://")) {
            int firstColon = trimmed.indexOf(':');
            int lastColon = trimmed.lastIndexOf(':');
            if (firstColon != -1 && firstColon != lastColon && !trimmed.startsWith("[") && trimmed.contains("]")) {
                return R.string.connect_input_ipv6_invalid;
            }
            if (trimmed.startsWith("[") && !trimmed.contains("]")) {
                return R.string.connect_input_ipv6_invalid;
            }
            if (trimmed.endsWith(":")) {
                return R.string.connect_input_port_invalid;
            }
        }
        return R.string.connect_input_invalid;
    }

    private String resolveHostLabel(ComputerManagerService.ComputerManagerBinder binder, URI address, String expectedHostId) {
        String uuid = expectedHostId;
        if ((uuid == null || uuid.isEmpty()) && address != null && "https".equals(address.getScheme())) {
            try {
                uuid = com.limelight.computers.HostInvite.deviceId(address.toString());
            } catch (IllegalArgumentException invalid) {
                LimeLog.warning("AddComputerManually ignored invalid host label URI: " + invalid.getMessage());
            }
        }
        if (binder != null && uuid != null && !uuid.isEmpty()) {
            ComputerDetails known = binder.getComputer(uuid);
            if (known != null) {
                String name = com.limelight.piulink.DeviceRemarks.displayName(this, known);
                if (name != null && !name.trim().isEmpty()) return name;
            }
        }
        if (address != null && !"https".equals(address.getScheme()) && address.getHost() != null) {
            return address.getHost();
        }
        return getString(R.string.device_host_identity);
    }

    private String formatAddErrorMessage(int message, ConnectionAttempt attempt) {
        if (message == R.string.device_companion_port_unreachable) {
            int port = (attempt != null && attempt.companionPort > 0)
                    ? attempt.companionPort
                    : com.limelight.piulink.access.DeviceAccessFlow.DEFAULT_PORT;
            return getString(R.string.device_companion_port_unreachable, port);
        }
        return getString(message);
    }

    private static final class ConnectionAttempt {
        String stage;
        String reason = "unknown";
        int companionPort;

        ConnectionAttempt(String stage) { this.stage = stage; }

        void progress(int label) {
            if (label == R.string.connection_lookup_invite || label == R.string.connection_verify_invite_identity ||
                    label == R.string.connection_register_punch) stage = "signal";
            else if (label == R.string.connection_probe_punch || label == R.string.connection_verify_tunnel) stage = "p2p";
            else if (label == R.string.connection_probe_lan || label == R.string.connection_verifying_saved_host) stage = "host";
            else if (label == R.string.invite_authorizing) stage = "auth";
            else if (label == R.string.invite_preparing) stage = "stream";
        }
    }

    private int addPc(ComputerManagerService.ComputerManagerBinder binder, URI address, boolean punch, String expectedHostId, String password, boolean askOwner, String pin, java.util.concurrent.atomic.AtomicReference<String> connectedId, android.os.CancellationSignal cancellation, ConnectionAttempt attempt, Runnable onAuthorizing) throws InterruptedException, com.limelight.piulink.access.DeviceAccessFlow.ConfirmHost {
        if ("https".equals(address.getScheme())) {
            try {
                Thread request = Thread.currentThread();
                if (!binder.addInvite(address.toString(), punch, expectedHostId, password, askOwner,
                        stage -> {
                            attempt.progress(stage);
                            if (stage == R.string.invite_authorizing && onAuthorizing != null) {
                                onAuthorizing.run();
                                return;
                            }
                            dispatchApproval(() -> {
                                if (addThread == request && visible && !isFinishing()) {
                                    String label = getString(stage);
                                    if (progress != null) progress.setMessage(label);
                                    if (approvalDialog != null && approvalDialog.isShowing()) {
                                        approvalDialog.updateStatusMessage(label);
                                    }
                                }
                            });
                        }, cancellation)) {
                    attempt.reason = "unreachable";
                    return R.string.invite_no_route;
                }
                connectedId.set(com.limelight.computers.HostInvite.deviceId(address.toString()));
                return R.string.addpc_success;
            }
            catch (com.limelight.piulink.access.DeviceAccessFlow.CompanionUnreachableException companionErr) {
                attempt.stage = "auth";
                attempt.reason = "companion_unreachable";
                attempt.companionPort = companionErr.port;
                return R.string.device_companion_port_unreachable;
            }
            catch (com.limelight.piulink.access.DeviceAccessFlow.AuthRequired access) {
                attempt.stage = "auth";
                attempt.reason = "rejected";
                return accessMessage(access.status);
            }
            catch (com.limelight.computers.DirectInviteTunnel.PublicDirectDisabled closed) {
                attempt.stage = "p2p_config";
                attempt.reason = "rejected";
                return R.string.invite_public_entry_closed;
            }
            catch (com.limelight.computers.DirectInviteTunnel.PunchUnsuccessful failure) {
                attempt.stage = "p2p_punch";
                attempt.reason = com.limelight.DiagnosticReport.connectionReason(failure);
                return failure.publicEntryReportedEnabled ? R.string.invite_punch_failed_entry_open : R.string.invite_punch_failed_entry_unknown;
            }
            catch (com.limelight.computers.DirectInviteTunnel.TunnelHostUnreachable failure) {
                attempt.stage = "p2p_host_unreachable";
                attempt.reason = "unreachable";
                return R.string.invite_tunnel_host_unreachable;
            }
            catch (java.io.FileNotFoundException offline) {
                attempt.reason = "offline";
                return R.string.invite_offline;
            }
            catch (java.io.IOException unavailable) {
                attempt.reason = com.limelight.DiagnosticReport.connectionReason(unavailable);
                return R.string.invite_unavailable;
            }
        }
        String host = address.getHost();
        if (host.startsWith("[") && host.endsWith("]")) host = host.substring(1, host.length() - 1);
        ComputerDetails details = new ComputerDetails();
        details.manualAddress = new ComputerDetails.AddressTuple(host,
                address.getPort() == -1 ? NvHTTP.getEffectiveDefaultHttpPort(this) : address.getPort());
        try {
            connectedId.set(binder.addDirect(details.manualAddress, expectedHostId, pin, password, askOwner, cancellation));
            if (connectedId.get() != null) return R.string.addpc_success;
        } catch (com.limelight.piulink.access.DeviceAccessFlow.ConfirmHost first) { throw first; }
        catch (com.limelight.piulink.access.DeviceAccessFlow.CompanionUnreachableException companionErr) {
            attempt.stage = "auth";
            attempt.reason = "companion_unreachable";
            attempt.companionPort = companionErr.port;
            return R.string.device_companion_port_unreachable;
        }
        catch (com.limelight.piulink.access.DeviceAccessFlow.AuthRequired auth) {
            attempt.stage = "auth";
            attempt.reason = "rejected";
            return accessMessage(auth.status);
        }
        catch (java.io.IOException error) {
            attempt.reason = com.limelight.DiagnosticReport.connectionReason(error);
            return R.string.direct_host_unavailable;
        }
        if (Thread.currentThread().isInterrupted()) throw new InterruptedException();
        boolean vpn = NetHelper.isActiveNetworkVpn(this);
        if (!vpn && isWrongSubnetSiteLocalAddress(host)) return R.string.addpc_wrong_sitelocal;
        if (!vpn && !NetHelper.isPrivateHostAddress(host)) {
            int ports = MoonBridge.testClientConnectivity(ServerHelper.CONNECTION_TEST_SERVER, 443,
                    MoonBridge.ML_PORT_FLAG_TCP_47984 | MoonBridge.ML_PORT_FLAG_TCP_47989);
            if (ports != MoonBridge.ML_TEST_RESULT_INCONCLUSIVE && ports != 0) return R.string.nettest_text_blocked;
        }
        return R.string.addpc_fail;
    }

    private static int accessMessage(String status) {
        if (com.limelight.piulink.access.DeviceAccessFlow.isDeclined(status)) {
            return R.string.device_owner_declined;
        }
        int prompt = com.limelight.piulink.access.DeviceAccessFlow.passwordPrompt(status);
        if (prompt != 0) return prompt;
        switch (status) {
            case "InviteRequired": return R.string.device_access_invite_first;
            case "RateLimited": return R.string.device_access_rate_limited;
            case "RouteDisabled": return R.string.invite_public_entry_closed;
            default: return R.string.device_access_unavailable;
        }
    }

    private static boolean showsPasswordPrompt(int message) {
        return message == R.string.device_access_password || message == R.string.device_access_password_wrong ||
                message == R.string.device_approval_timeout || message == R.string.device_approval_no_reply;
    }

    private void dismissProgress() {
        if (progress != null) { progress.dismiss(); progress = null; }
    }

    private void dismissApprovalDialog() {
        if (approvalDialog != null) {
            approvalDialog.dismissSilently();
            approvalDialog = null;
        }
    }

    private void cancelPasswordAttemptOnly() {
        if (passwordThread != null) {
            passwordThread.interrupt();
            passwordThread = null;
        }
        if (passwordCancellation != null) {
            passwordCancellation.cancel();
            passwordCancellation = null;
        }
    }

    private void cancelAdd() {
        approvalHandler.removeCallbacks(expireStoppedApproval);
        pendingApprovalUi.clear();
        approvalSessionId++;
        wrongPasswordAttempts = 0;
        pendingAddress = null;
        if (addThread != null) {
            addThread.interrupt();
            addThread = null;
        }
        if (accessCancellation != null) {
            accessCancellation.cancel();
            accessCancellation = null;
        }
        cancelPasswordAttemptOnly();
        dismissApprovalDialog();
        dismissProgress();
    }

    @Override
    public void onConfigurationChanged(android.content.res.Configuration config) {
        super.onConfigurationChanged(config);
        boolean wide = config.orientation == android.content.res.Configuration.ORIENTATION_LANDSCAPE
                && config.screenWidthDp >= 840;
        if (wide == (findViewById(R.id.connectionLocalModel) != null)) return;

        // Keep the live controls and listeners when switching layout during authentication.
        View focused = getCurrentFocus();
        android.view.ViewGroup replacement = (android.view.ViewGroup) getLayoutInflater()
                .inflate(R.layout.activity_add_computer_manually, null);
        for (int id : new int[] { R.id.connectionTopBar, R.id.connectionForm, R.id.connectionShortcuts }) {
            View current = findViewById(id);
            View slot = replacement.findViewById(id);
            android.view.ViewGroup parent = (android.view.ViewGroup) slot.getParent();
            int index = parent.indexOfChild(slot);
            android.view.ViewGroup.LayoutParams params = slot.getLayoutParams();
            parent.removeView(slot);
            ((android.view.ViewGroup) current.getParent()).removeView(current);
            parent.addView(current, index, params);
        }
        setContentView(replacement);
        UiHelper.notifyNewRootView(this);
        bindLocalModel();
        configurePaneFocusOrder();
        if (focused != null && focused.isAttachedToWindow()) focused.requestFocus();
    }

    private void bindLocalModel() {
        TextView localModel = findViewById(R.id.connectionLocalModel);
        if (localModel != null) localModel.setText(android.os.Build.MODEL);
    }

    @Override protected void onStart() {
        super.onStart();
        visible = true;
        approvalHandler.removeCallbacks(expireStoppedApproval);
        while (!pendingApprovalUi.isEmpty() && !isFinishing()) pendingApprovalUi.removeFirst().run();
        if (isFinishing()) return;
        startSavedRoute();
        startPendingAdd();
        if (serviceBound && autoAddHost != null && !autoAddHost.isEmpty()) {
            String initial = autoAddHost;
            autoAddHost = null;
            submitAddress(initial);
        }
    }

    @Override protected void onStop() {
        visible = false;
        connectionPassword.setTransformationMethod(android.text.method.PasswordTransformationMethod.getInstance());
        ((android.widget.Button) findViewById(R.id.togglePassword)).setText(R.string.access_show);
        if (isFinishing() || isChangingConfigurations()) {
            cancelAdd();
            Dialog.closeDialogs(this);
        } else {
            // A short trip to a password manager must not tear down approval.
            approvalHandler.postDelayed(expireStoppedApproval, 60_000L);
        }
        super.onStop();
    }

    @Override protected void onDestroy() {
        cancelAdd();
        Dialog.closeDialogs(this);
        if (serviceBound) unbindService(serviceConnection);
        super.onDestroy();
    }

    @Override protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request != 4726 || result != RESULT_OK || data == null) return;
        String value = data.getStringExtra("SCAN_RESULT");
        if (value == null || value.length() > 8192 ||
                (com.limelight.computers.HostInvite.parseUri(value) == null &&
                 com.limelight.computers.HostInvite.parsePresentation(value) == null)) {
            showAddressError(R.string.invalid_invite_qr);
            return;
        }
        hostText.setText(value);
        submitAddress(value);
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        UiHelper.setLocale(this);

        setContentView(R.layout.activity_add_computer_manually);

        UiHelper.notifyNewRootView(this);
        bindLocalModel();

        this.hostText = findViewById(R.id.hostTextView);
        addressError = findViewById(R.id.connectionAddressError);
        passwordHelp = findViewById(R.id.connectionPasswordHelp);
        View scan = findViewById(R.id.scanInvite);
        if (scan != null) {
            scan.setVisibility(getPackageManager().hasSystemFeature(android.content.pm.PackageManager.FEATURE_CAMERA_ANY) ? View.VISIBLE : View.GONE);
            scan.setOnClickListener(v -> {
                startActivityForResult(
                        new com.journeyapps.barcodescanner.ScanOptions().setDesiredBarcodeFormats("QR_CODE")
                                .setCaptureActivity(com.limelight.piulink.InviteScanActivity.class)
                                .setOrientationLocked(false).setBeepEnabled(false).setBarcodeImageEnabled(false).createScanIntent(this), 4726);
                com.limelight.piulink.PiuLinkTransitions.applyModalEnter(this);
            });
        }
        requestOwnerButton = findViewById(R.id.requestOwner);
        requestOwnerButton.setOnClickListener(view ->
                submitAddress(hostText.getText().toString(), forcePunch, pendingHostId, true));
        this.connectionPassword = findViewById(R.id.connectionPassword);
        android.widget.Button togglePassword = findViewById(R.id.togglePassword);
        togglePassword.setOnClickListener(view -> {
            boolean masked = connectionPassword.getTransformationMethod() != null;
            connectionPassword.setTransformationMethod(masked ? null : android.text.method.PasswordTransformationMethod.getInstance());
            connectionPassword.setSelection(connectionPassword.length());
            togglePassword.setText(masked ? R.string.access_hide : R.string.access_show);
        });
        this.connectionPassword.setOnEditorActionListener((field, action, event) -> {
            if (action != EditorInfo.IME_ACTION_DONE) return false;
            submitAddress(hostText.getText().toString(), forcePunch, pendingHostId);
            return true;
        });
        autoAddHost = getIntent().getStringExtra(EXTRA_AUTO_ADD_HOST);
        if (autoAddHost != null && !autoAddHost.isEmpty()) {
            hostText.setText(autoAddHost);
        }
        String autoAddPassword = getIntent().getStringExtra(EXTRA_AUTO_ADD_PASSWORD);
        if (autoAddPassword != null && !autoAddPassword.isEmpty()) {
            connectionPassword.setText(autoAddPassword);
        }
        hostText.setImeOptions(EditorInfo.IME_ACTION_DONE | EditorInfo.IME_FLAG_NO_EXTRACT_UI);
        hostText.setOnEditorActionListener(new TextView.OnEditorActionListener() {
            @Override
            public boolean onEditorAction(TextView textView, int actionId, KeyEvent keyEvent) {
                if (actionId == EditorInfo.IME_ACTION_DONE ||
                        (keyEvent != null &&
                                keyEvent.getAction() == KeyEvent.ACTION_DOWN &&
                                keyEvent.getKeyCode() == KeyEvent.KEYCODE_ENTER)) {
                    return handleDoneEvent();
                }
                else if (actionId == EditorInfo.IME_ACTION_PREVIOUS) {
                    // This is how the Fire TV dismisses the keyboard
                    InputMethodManager imm = (InputMethodManager)getSystemService(Context.INPUT_METHOD_SERVICE);
                    imm.hideSoftInputFromWindow(hostText.getWindowToken(), 0);
                    return false;
                }

                return false;
            }
        });

        findViewById(R.id.addPcButton).setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View view) {
                handleDoneEvent();
            }
        });
        findViewById(R.id.historyButton).setOnClickListener(view -> showHistory());
        View punch = findViewById(R.id.punchButton);
        punch.setOnClickListener(view -> submitAddress(hostText.getText().toString(), true));
        hostText.addTextChangedListener(new android.text.TextWatcher() {
            public void beforeTextChanged(CharSequence s, int start, int count, int after) {}
            public void afterTextChanged(android.text.Editable s) {}
            public void onTextChanged(CharSequence s, int start, int before, int count) {
                cancelAdd();
                confirmedPin = null;
                pendingHostId = null;
                forcePunch = false;
                connectionPassword.setText("");
                showAddressError(0);
                requestOwnerButton.setVisibility(View.GONE);
                showPasswordHelp(0);
                updateInviteAction(punch);
            }
        });
        updateInviteAction(punch);
        findViewById(R.id.addPcBackButton).setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View view) {
                finish();
            }
        });
        findViewById(R.id.addPcPrivateNetworkButton).setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View view) {
                TailscaleLauncher.openAppOrPlayStore(AddComputerManually.this);
            }
        });

        for (int btnId : new int[]{
                R.id.addPcButton, R.id.requestOwner, R.id.punchButton, R.id.scanInvite,
                R.id.historyButton, R.id.addPcPrivateNetworkButton, R.id.addPcBackButton, R.id.togglePassword
        }) {
            View btn = findViewById(btnId);
            if (btn != null) com.limelight.utils.FluidMotion.installPressSpring(btn);
        }
        View form = findViewById(R.id.connectionForm);
        if (form instanceof android.view.ViewGroup) {
            form.post(() -> com.limelight.utils.FluidMotion.staggerChildren((android.view.ViewGroup) form, 0));
        }

        // Bind to the ComputerManager service
        serviceBound = bindService(new Intent(AddComputerManually.this,
                    ComputerManagerService.class), serviceConnection, Service.BIND_AUTO_CREATE);
    }

    private void updateInviteAction(View punch) {
        boolean invitation = com.limelight.computers.HostInvite.parseUri(hostText.getText().toString().trim()) != null;
        punch.setVisibility(invitation ? View.VISIBLE : View.GONE);
        configurePaneFocusOrder();
    }

    private void configurePaneFocusOrder() {
        View backBtn = findViewById(R.id.addPcBackButton);
        View historyBtn = findViewById(R.id.historyButton);
        View privateNetBtn = findViewById(R.id.addPcPrivateNetworkButton);
        View hostField = findViewById(R.id.hostTextView);
        View pwdField = findViewById(R.id.connectionPassword);
        View togglePwd = findViewById(R.id.togglePassword);
        View connectBtn = findViewById(R.id.addPcButton);
        View ownerBtn = findViewById(R.id.requestOwner);
        View punchBtn = findViewById(R.id.punchButton);
        View scanBtn = findViewById(R.id.scanInvite);
        boolean twoPane = findViewById(R.id.connectionLocalModel) != null;

        View[] all = new View[] {
                backBtn, historyBtn, privateNetBtn, hostField, pwdField,
                togglePwd, connectBtn, ownerBtn, punchBtn, scanBtn
        };
        if (!twoPane) {
            for (View v : all) {
                if (v == null) continue;
                v.setNextFocusLeftId(View.NO_ID);
                v.setNextFocusRightId(View.NO_ID);
                v.setNextFocusUpId(View.NO_ID);
                v.setNextFocusDownId(View.NO_ID);
            }
            return;
        }

        if (backBtn != null) {
            backBtn.setNextFocusUpId(R.id.addPcBackButton);
            backBtn.setNextFocusLeftId(R.id.addPcBackButton);
            backBtn.setNextFocusRightId(R.id.hostTextView);
            backBtn.setNextFocusDownId(R.id.historyButton);
        }
        if (historyBtn != null) {
            historyBtn.setNextFocusUpId(R.id.addPcBackButton);
            historyBtn.setNextFocusLeftId(R.id.historyButton);
            historyBtn.setNextFocusRightId(R.id.addPcPrivateNetworkButton);
            historyBtn.setNextFocusDownId(R.id.historyButton);
        }
        if (privateNetBtn != null) {
            privateNetBtn.setNextFocusUpId(R.id.addPcBackButton);
            privateNetBtn.setNextFocusLeftId(R.id.historyButton);
            privateNetBtn.setNextFocusRightId(R.id.hostTextView);
            privateNetBtn.setNextFocusDownId(R.id.addPcPrivateNetworkButton);
        }
        if (hostField != null) {
            hostField.setNextFocusLeftId(R.id.addPcBackButton);
            hostField.setNextFocusUpId(R.id.addPcBackButton);
            hostField.setNextFocusDownId(R.id.connectionPassword);
            hostField.setNextFocusRightId(R.id.hostTextView);
        }
        if (pwdField != null) {
            pwdField.setNextFocusUpId(R.id.hostTextView);
            pwdField.setNextFocusLeftId(R.id.addPcPrivateNetworkButton);
            pwdField.setNextFocusRightId(R.id.togglePassword);
            pwdField.setNextFocusDownId(R.id.addPcButton);
        }
        if (togglePwd != null) {
            togglePwd.setNextFocusUpId(R.id.hostTextView);
            togglePwd.setNextFocusLeftId(R.id.connectionPassword);
            togglePwd.setNextFocusRightId(R.id.togglePassword);
            togglePwd.setNextFocusDownId(R.id.addPcButton);
        }

        java.util.ArrayList<View> actionStack = new java.util.ArrayList<>(4);
        for (View action : new View[] { connectBtn, ownerBtn, punchBtn, scanBtn }) {
            if (action != null && action.getVisibility() == View.VISIBLE) {
                actionStack.add(action);
            }
        }
        for (int i = 0; i < actionStack.size(); i++) {
            View cur = actionStack.get(i);
            int upId = (i == 0) ? R.id.connectionPassword : actionStack.get(i - 1).getId();
            int downId = (i + 1 < actionStack.size()) ? actionStack.get(i + 1).getId() : cur.getId();
            cur.setNextFocusUpId(upId);
            cur.setNextFocusDownId(downId);
            cur.setNextFocusLeftId(R.id.addPcPrivateNetworkButton);
            cur.setNextFocusRightId(cur.getId());
        }
    }

    private void startSavedRoute() {
        String id = getIntent().getStringExtra(EXTRA_ROUTE_HOST);
        String key = getIntent().getStringExtra(EXTRA_ROUTE_KEY);
        if (!visible || managerBinder == null || id == null || key == null) return;
        getIntent().removeExtra(EXTRA_ROUTE_KEY);
        for (com.limelight.computers.ConnectionHistory host : managerBinder.connectionHistory()) {
            if (!id.equalsIgnoreCase(host.uuid)) continue;
            for (com.limelight.computers.ConnectionHistory.Route route : host.routes) {
                if (key.equals(route.key)) { connectRoute(host, route); return; }
            }
        }
        showAddressError(R.string.history_route_gone);
    }

    private void connectRoute(com.limelight.computers.ConnectionHistory host, com.limelight.computers.ConnectionHistory.Route route) {
        hostText.setText(route.value);
        submitAddress(route.value, false, host.uuid);
    }

    private void showHistory() {
        if (managerBinder == null) { showAddressError(R.string.error_manager_not_running); return; }
        ConnectionRoutePicker.show(this, managerBinder, null, this::connectRoute);
    }

    // Returns true if the event should be eaten
    private boolean handleDoneEvent() {
        if (!serviceBound) showAddressError(R.string.error_manager_not_running);
        else submitAddress(hostText.getText().toString(), forcePunch, pendingHostId);
        return true;
    }

    private void showAddressError(int message) {
        if (message != 0) addressError.setText(message);
        addressError.setVisibility(message == 0 ? View.GONE : View.VISIBLE);
    }

    private void showPasswordHelp(int message) {
        passwordHelp.setText(message == 0 ? R.string.access_password_hint : message);
        passwordHelp.setTextColor(ContextCompat.getColor(AddComputerManually.this, message == 0 ? R.color.piulink_text_secondary : R.color.piulink_danger));
    }

    @Override
    public void finish() {
        super.finish();
        com.limelight.piulink.PiuLinkTransitions.applyBack(this);
    }
}
