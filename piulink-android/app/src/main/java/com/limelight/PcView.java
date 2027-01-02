package com.limelight;

import com.limelight.utils.TouchDialog;

import java.io.FileNotFoundException;
import java.io.IOException;
import java.net.UnknownHostException;

import com.limelight.binding.PlatformBinding;
import com.limelight.binding.crypto.AndroidCryptoProvider;
import com.limelight.computers.ComputerManagerListener;
import com.limelight.computers.ComputerManagerService;
import com.limelight.grid.PcGridAdapter;
import com.limelight.grid.assets.DiskAssetLoader;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.nvstream.http.PairingManager.PairState;
import com.limelight.nvstream.wol.WakeOnLanSender;
import com.limelight.piulink.ConnectionAssistantDialog;
import com.limelight.preferences.AddComputerManually;
import com.limelight.preferences.GlPreferences;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamSettings;
import com.limelight.ui.AdapterFragment;
import com.limelight.ui.AdapterFragmentCallbacks;
import com.limelight.utils.Dialog;
import com.limelight.utils.ReminderNotifications;
import com.limelight.utils.HelpLauncher;
import com.limelight.utils.NetHelper;
import com.limelight.utils.TailscaleLauncher;
import com.limelight.utils.ServerHelper;
import com.limelight.piulink.transfer.FileTransferClient;
import com.limelight.utils.ShortcutHelper;
import com.limelight.utils.UiHelper;

import android.app.Activity;
import com.limelight.utils.ThemedActivity;
import android.app.ActivityManager;
import android.app.Service;
import android.content.ComponentName;
import android.content.Intent;
import android.content.ServiceConnection;
import android.content.res.Configuration;
import android.opengl.GLSurfaceView;
import android.os.Build;
import android.os.Bundle;
import android.os.IBinder;
import android.preference.PreferenceManager;
import android.view.ContextMenu;
import android.view.Menu;
import android.view.MenuItem;
import android.view.View;
import android.view.ViewGroup;
import android.view.ContextMenu.ContextMenuInfo;
import android.view.View.OnClickListener;
import android.widget.AbsListView;
import android.widget.AdapterView;
import android.widget.TextView;
import android.widget.AdapterView.OnItemClickListener;
import android.widget.Toast;
import android.widget.AdapterView.AdapterContextMenuInfo;

import org.xmlpull.v1.XmlPullParserException;

import javax.microedition.khronos.egl.EGLConfig;
import javax.microedition.khronos.opengles.GL10;

public class PcView extends ThemedActivity implements AdapterFragmentCallbacks {
    private com.limelight.piulink.HomeTabs homeTabs;
    private com.limelight.piulink.MatteHomeController matteHome;
    public static final String ACTION_SHOW_COMPUTERS = "labs.atipiu.piulink.SHOW_COMPUTERS";
    private int savedHomeTab;
    private int savedSettingsSection = -1;

    @Override protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        if (ACTION_SHOW_COMPUTERS.equals(intent.getAction())) {
            savedHomeTab = 0;
            if (homeTabs != null) homeTabs.select(0);
        }
    }

    public void reloadHomeSettings() {
        if (homeTabs != null) homeTabs.settings.reload();
        if (matteHome != null) matteHome.reloadSettings();
    }

    public void refreshHomePreferences() {
        if (pcGridAdapter != null) {
            pcGridAdapter.updateLayoutWithPreferences(this, PreferenceConfiguration.readPreferences(this));
            pcGridAdapter.notifyDataSetChanged();
        }
    }

    @Override public void onBackPressed() {
        if (desktopRouteRequest != null) {
            cancelRouteRequest();
            return;
        }
        if (matteHome != null) {
            matteHome.onBackPressed(this::performDefaultBack);
            return;
        }
        if (homeTabs != null && homeTabs.back()) return;
        super.onBackPressed();
    }

    private void performDefaultBack() {
        if (!isFinishing() && !isDestroyed()) {
            super.onBackPressed();
        }
    }

    @Override protected void onSaveInstanceState(Bundle state) {
        state.putString("pendingSendFileUuid", pendingSendFileUuid);
        if (homeTabs != null) {
            state.putBoolean("home_settings_open", homeTabs.selected() == 1);
            state.putInt("home_section", homeTabs.settings.getSection());
        }
        super.onSaveInstanceState(state);
    }
    private View noPcFoundLayout;
    private PcGridAdapter pcGridAdapter;
    private TextView tvContinue;
    private boolean homeInteracted;

    @Override public void onUserInteraction() {
        super.onUserInteraction();
        homeInteracted = true;
    }
    private ShortcutHelper shortcutHelper;
    private ComputerManagerService.ComputerManagerBinder managerBinder;
    private boolean serviceBound;
    private android.app.AlertDialog connectionAssistantDialog;
    private boolean pairingInProgress;
    private boolean openingLibrary;
    private static final int REQUEST_DESKTOP_ROUTE = 4803;
    private static final int REQUEST_MATTE_SCAN_QR = 4804;
    private static final int REQUEST_MATTE_PICK_FILES = 4805;
    private static final int REQUEST_MATTE_SEND_FILES = 4806;
    private Thread desktopRouteRequest;
    private Thread directLaunchRequest;
    private volatile long directLaunchGeneration;
    private ReminderNotifications.Progress routeProgress;
    private String manualDesktopId;
    private static volatile String pendingRepairUuid;

    public static void requestRepair(String uuid) {
        if (uuid != null && !uuid.trim().isEmpty()) {
            pendingRepairUuid = uuid.trim();
        }
    }
    private String pendingSendFileUuid;
    private ComputerDetails pendingAccessPc;
    private String confirmedAccessPin;
    private int accessSessionId;
    private int wrongPasswordAttempts;
    private Thread approvalAuthThread;
    private android.os.CancellationSignal approvalAuthCancellation;
    private Thread passwordAuthThread;
    private android.os.CancellationSignal passwordAuthCancellation;
    private volatile boolean pairingCancelled;
    private boolean freezeUpdates, runningPolling, inForeground, completeOnCreateCalled;
    private final java.util.Map<String, String> warmedDisplayRoutes = new java.util.HashMap<>();
    private final ServiceConnection serviceConnection = new ServiceConnection() {
        public void onServiceConnected(ComponentName className, IBinder binder) {
            final ComputerManagerService.ComputerManagerBinder localBinder =
                    ((ComputerManagerService.ComputerManagerBinder)binder);

            // ServiceConnection callbacks run on the main thread. Publish the binder here instead
            // of from the worker below so onPause()/onResume() cannot observe a stale null value.
            managerBinder = localBinder;
            startComputerUpdates();
            openSelectedDesktop();
            processPendingRepair();

            // Wait in a separate thread to avoid stalling the UI
            new Thread() {
                @Override
                public void run() {
                    // Wait for the binder to be ready
                    localBinder.waitForReady();

                    // Activity lifecycle state belongs to the main thread. Posting this also
                    // makes a host added in the secondary activity appear immediately when the
                    // computer list resumes.
                    PcView.this.runOnUiThread(new Runnable() {
                        @Override
                        public void run() {
                            if (managerBinder == localBinder) {
                                startComputerUpdates();
                            }
                        }
                    });

                    // Force a keypair to be generated early to avoid discovery delays
                    new AndroidCryptoProvider(PcView.this).getClientCertificate();
                }
            }.start();
        }

        public void onServiceDisconnected(ComponentName className) {
            managerBinder = null;
        }
    };

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);

        // Only reinitialize views if completeOnCreate() was called
        // before this callback. If it was not, completeOnCreate() will
        // handle initializing views with the config change accounted for.
        // This is not prone to races because both callbacks are invoked
        // in the main thread.
        if (completeOnCreateCalled) {
            // Reinitialize views just in case orientation changed
            initializeViews();
        }
    }

    private final static int UNPAIR_ID = 3;
    private final static int WOL_ID = 4;
    private final static int DELETE_ID = 5;
    private final static int RESUME_ID = 6;
    private final static int QUIT_ID = 7;
    private final static int VIEW_DETAILS_ID = 8;
    private final static int FULL_APP_LIST_ID = 9;
    private final static int TEST_NETWORK_ID = 10;
    private final static int GAMESTREAM_EOL_ID = 11;
    private final static int TERMINAL_ID = 12;
    private static final int CONNECTION_METHODS_ID = 25;
    private static final int AUTO_MIC_ID = 13;
    private static final int REMARK_ID = 26;
    private static final int UNLOCK_CREDENTIAL_ID = 27;

    private void initializeViews() {
        if (homeTabs != null) {
            savedHomeTab = homeTabs.selected();
            savedSettingsSection = homeTabs.settings.getSection();
        }
        android.app.Fragment previousSettings = getFragmentManager().findFragmentByTag("home_settings");
        if (previousSettings != null) {
            getFragmentManager().beginTransaction().remove(previousSettings).commitAllowingStateLoss();
            getFragmentManager().executePendingTransactions();
        }
        boolean touchHome = UiHelper.isTouchscreenClient(this);
        if (touchHome && matteHome == null) {
            try {
                matteHome = new com.limelight.piulink.MatteHomeController(this, createMatteCallbacks());
            } catch (android.content.res.Resources.NotFoundException | android.util.AndroidRuntimeException unavailable) {
                LimeLog.warning("System WebView unavailable; using native device list");
            }
        }
        if (touchHome && matteHome != null) {
            homeTabs = null;
            noPcFoundLayout = null;
            tvContinue = null;
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                setShouldDockBigOverlays(false);
            }
            PreferenceManager.setDefaultValues(this, R.xml.preferences, false);
            pcGridAdapter.updateLayoutWithPreferences(this, PreferenceConfiguration.readPreferences(this));
            UiHelper.notifyStreamEnded(this);
            if (matteHome.getWebView().getParent() instanceof ViewGroup) {
                ((ViewGroup) matteHome.getWebView().getParent()).removeView(matteHome.getWebView());
            }
            setContentView(matteHome.getWebView());
            configureMatteEdgeToEdge();
            matteHome.attachInsets();
            syncMatteComputers();
            return;
        }
        setContentView(UiHelper.isTelevision(this) ? R.layout.activity_pc_tv : R.layout.activity_pc_view);
        tvContinue = findViewById(R.id.tvContinue);

        UiHelper.notifyNewRootView(this);

        // Allow floating expanded PiP overlays while browsing PCs
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            setShouldDockBigOverlays(false);
        }

        // Set default preferences if we've never been run
        PreferenceManager.setDefaultValues(this, R.xml.preferences, false);

        // Set the correct layout for the PC grid
        pcGridAdapter.updateLayoutWithPreferences(this, PreferenceConfiguration.readPreferences(this));

        if (!touchHome) {
            View settingsButton = findViewById(R.id.settingsButton);
            View terminalButton = findViewById(R.id.terminalButton);
            View tailscaleButton = findViewById(R.id.tailscaleButton);
            if (getResources().getConfiguration().orientation == Configuration.ORIENTATION_PORTRAIT) {
                ((View) settingsButton.getParent()).setVisibility(View.GONE);
            } else {
                settingsButton.setVisibility(View.GONE);
                terminalButton.setVisibility(View.GONE);
                tailscaleButton.setVisibility(View.GONE);
            }
            settingsButton.setOnClickListener(v -> {
                startActivity(new Intent(this, StreamSettings.class));
                com.limelight.piulink.PiuLinkTransitions.applyForward(this);
            });
            terminalButton.setOnClickListener(v -> {
                startActivity(new Intent(this, com.limelight.piulink.ssh.TerminalHub.class));
                com.limelight.piulink.PiuLinkTransitions.applyForward(this);
            });
            tailscaleButton.setOnClickListener(v -> TailscaleLauncher.openAppOrPlayStore(this));
        }
        homeTabs = new com.limelight.piulink.HomeTabs(this);
        homeTabs.settings.select(savedSettingsSection);
        homeTabs.select(savedHomeTab);
        View addPc = findViewById(R.id.manuallyAddPc);
        addPc.setOnClickListener(v -> openAddComputer());
        com.limelight.utils.FluidMotion.installPressSpring(addPc);
        View history = findViewById(R.id.homeHistory);
        if (history != null) {
            history.setOnClickListener(v -> openRoutePicker(null));
            com.limelight.utils.FluidMotion.installPressSpring(history);
        }
        View emptyAddComputerButton = findViewById(R.id.emptyAddPcButton);
        View emptyTailscaleButton = findViewById(R.id.emptyTailscaleButton);
        View emptyHelpButton = findViewById(R.id.emptyHelpButton);
        for (View emptyBtn : new View[]{emptyAddComputerButton, emptyTailscaleButton, emptyHelpButton}) {
            if (emptyBtn != null) com.limelight.utils.FluidMotion.installPressSpring(emptyBtn);
        }

        emptyAddComputerButton.setOnClickListener(new OnClickListener() {
            @Override
            public void onClick(View v) {
                openAddComputer();
            }
        });
        emptyTailscaleButton.setOnClickListener(new OnClickListener() {
            @Override
            public void onClick(View v) {
                TailscaleLauncher.openAppOrPlayStore(PcView.this);
            }
        });
        emptyHelpButton.setOnClickListener(new OnClickListener() {
            @Override
            public void onClick(View v) {
                startActivity(new Intent(PcView.this, com.limelight.piulink.SetupActivity.class));
                com.limelight.piulink.PiuLinkTransitions.applyForward(PcView.this);
            }
        });

        getFragmentManager().beginTransaction()
            .replace(R.id.pcFragmentContainer, new AdapterFragment())
            .commitAllowingStateLoss();

        noPcFoundLayout = findViewById(R.id.no_pc_found_layout);
        if (pcGridAdapter.getCount() == 0) {
            noPcFoundLayout.setVisibility(View.VISIBLE);
        }
        else {
            noPcFoundLayout.setVisibility(View.INVISIBLE);
        }
        pcGridAdapter.notifyDataSetChanged();
        refreshTvContinue();
    }

    private void autoOpenDesktop(ComputerDetails pc) {
        openSavedDesktop(pc, false);
    }

    private void openSavedDesktop(ComputerDetails pc, boolean invitationOnly) {
        openSavedDesktop(pc, invitationOnly, false);
    }

    private void openSavedDesktop(ComputerDetails pc, boolean invitationOnly, boolean networkChosen) {
        if (desktopRouteRequest != null || openingLibrary) return;
        if (pc.serverCert == null) {
            openHost(pc);
            return;
        }
        ComputerManagerService.ComputerManagerBinder manager = managerBinder;
        if (manager == null) {
            Toast.makeText(this, R.string.error_manager_not_running, Toast.LENGTH_SHORT).show();
            return;
        }
        if (invitationOnly && !networkChosen && com.limelight.piulink.InviteVpnChoice.offer(this,
                () -> openSavedDesktop(pc, true, true))) return;
        if (matteHome != null) {
            matteHome.setConnectingState(true,
                    getString(invitationOnly ? R.string.invite_finding : R.string.route_checking_saved),
                    pc.uuid);
        }
        desktopRouteRequest = new Thread(() -> {
            Thread request = Thread.currentThread();
            long started = android.os.SystemClock.elapsedRealtime();
            ComputerDetails peer = null;
            try {
                java.util.function.IntConsumer progress = stage -> runOnUiThread(() -> {
                    if (desktopRouteRequest == request) {
                        if (routeProgress != null) routeProgress.setMessage(getText(stage));
                        if (matteHome != null) matteHome.setConnectingState(true, getString(stage), pc.uuid);
                    }
                });
                peer = invitationOnly ? manager.resolveSavedInvitation(pc.uuid, progress)
                        : manager.resolveDesktopRoute(pc.uuid, progress);
            } catch (InterruptedException cancelled) {
                return;
            } catch (IOException | RuntimeException error) {
                LimeLog.warning("Desktop route unavailable (" + error.getClass().getSimpleName() + ")");
            }
            ComputerDetails result = peer;
            runOnUiThread(() -> {
                if (desktopRouteRequest != request || !inForeground || isFinishing()) return;
                LimeLog.info("PiuLink desktop route " + (result == null ? "unavailable" : "verified") +
                        " in " + (android.os.SystemClock.elapsedRealtime() - started) + " ms");
                cancelRouteRequest();
                if (manager == managerBinder && result != null && manager.selectDesktopRoute(result)) {
                    doAppList(result, false, false, true);
                } else {
                    DiagnosticReport.connection(this, "host", "unreachable", 0);
                    openRoutePicker(pc, !invitationOnly);
                }
            });
        }, "PiuLink desktop route");
        if (matteHome == null) {
            routeProgress = ReminderNotifications.connectionProgress(this, R.string.conn_establishing_title,
                    getText(R.string.connection_methods),
                    getString(invitationOnly ? R.string.invite_finding : R.string.route_checking_saved),
                    this::cancelRouteRequest);
        }
        desktopRouteRequest.start();
    }

    private void cancelRouteRequest() {
        directLaunchGeneration++;
        if (desktopRouteRequest != null) {
            desktopRouteRequest.interrupt();
            desktopRouteRequest = null;
        }
        if (directLaunchRequest != null) {
            directLaunchRequest.interrupt();
            directLaunchRequest = null;
        }
        openingLibrary = false;
        com.limelight.piulink.MonitorSelection.cancel(this);
        if (routeProgress != null) {
            routeProgress.dismiss();
            routeProgress = null;
        }
        if (matteHome != null) {
            matteHome.setConnectingState(false, "", "");
        }
    }

    @Override protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request == REQUEST_MATTE_SCAN_QR) {
            if (result == RESULT_OK && data != null) {
                String scanned = data.getStringExtra("SCAN_RESULT");
                if (scanned != null && !scanned.trim().isEmpty()) {
                    startActivityForResult(new Intent(this, AddComputerManually.class)
                            .putExtra(AddComputerManually.EXTRA_AUTO_ADD_HOST, scanned.trim()), REQUEST_DESKTOP_ROUTE);
                    com.limelight.piulink.PiuLinkTransitions.applyForward(this);
                }
            }
            return;
        }
        if (request == REQUEST_MATTE_PICK_FILES) {
            String targetUuid = pendingSendFileUuid;
            pendingSendFileUuid = null;
            if (result == RESULT_OK && data != null && targetUuid != null) {
                android.content.ClipData files = data.getClipData();
                if (files == null && data.getData() != null) {
                    files = android.content.ClipData.newRawUri("PiuLink", data.getData());
                }
                if (files != null) {
                    Intent transfer = new Intent(this, com.limelight.piulink.ssh.TransferActivity.class)
                            .setAction(Intent.ACTION_SEND_MULTIPLE)
                            .putExtra(com.limelight.piulink.ssh.TransferActivity.EXTRA_LIBRARY_HOST, targetUuid);
                    transfer.setClipData(files);
                    transfer.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
                    startActivityForResult(transfer, REQUEST_MATTE_SEND_FILES);
                    com.limelight.piulink.PiuLinkTransitions.applyModalEnter(this);
                }
            }
            return;
        }
        if (request == REQUEST_DESKTOP_ROUTE && result == RESULT_OK && data != null) {
            manualDesktopId = data.getStringExtra(AddComputerManually.EXTRA_ROUTE_HOST);
            openSelectedDesktop();
        }
    }

    private void openSelectedDesktop() {
        if (manualDesktopId == null || !inForeground || managerBinder == null) return;
        ComputerDetails peer = managerBinder.getComputer(manualDesktopId);
        manualDesktopId = null;
        if (peer != null && peer.serverCert != null) doAppList(peer, false, false, true);
        else if (peer != null) openHost(peer);
    }

    private void processPendingRepair() {
        String uuid = pendingRepairUuid;
        if (uuid == null || !inForeground || managerBinder == null) return;
        ComputerDetails peer = managerBinder.getComputer(uuid);
        if (peer == null) {
            pendingRepairUuid = null;
            return;
        }
        if (peer.state != ComputerDetails.State.ONLINE || peer.activeAddress == null) {
            return;
        }
        pendingRepairUuid = null;
        doPair(peer);
    }

    private void openRoutePicker(ComputerDetails pc) {
        openRoutePicker(pc, false);
    }

    private void openRoutePicker(ComputerDetails pc, boolean autoFailed) {
        if (managerBinder == null) {
            Toast.makeText(this, R.string.error_manager_not_running, Toast.LENGTH_SHORT).show();
            return;
        }
        int title = pc == null ? R.string.connection_history :
                autoFailed ? R.string.route_choose_after_failure : R.string.connection_methods;
        com.limelight.preferences.ConnectionRoutePicker.show(this, managerBinder, pc == null ? null : pc.uuid, title, (host, route) -> {
                startActivityForResult(new Intent(this, AddComputerManually.class)
                        .putExtra(AddComputerManually.EXTRA_ROUTE_HOST, host.uuid)
                        .putExtra(AddComputerManually.EXTRA_ROUTE_KEY, route.key), REQUEST_DESKTOP_ROUTE);
                com.limelight.piulink.PiuLinkTransitions.applyForward(this);
        });
    }

    private void openAddComputer() {
        startActivityForResult(new Intent(this, AddComputerManually.class), REQUEST_DESKTOP_ROUTE);
        com.limelight.piulink.PiuLinkTransitions.applyForward(this);
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        if (savedInstanceState != null) {
            savedHomeTab = ACTION_SHOW_COMPUTERS.equals(getIntent().getAction()) ? 0 : (savedInstanceState.getBoolean("home_settings_open", savedInstanceState.getInt("home_tab", 0) == 2) ? 1 : 0);
            savedSettingsSection = savedInstanceState.getInt("home_section", -1);
            pendingSendFileUuid = savedInstanceState.getString("pendingSendFileUuid");
        }
        if (ACTION_SHOW_COMPUTERS.equals(getIntent().getAction())) getIntent().setAction(null);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                    android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT, this::onBackPressed);
        }

        // Assume we're in the foreground when created to avoid a race
        // between binding to CMS and onResume()
        inForeground = true;

        // Create a GLSurfaceView to fetch GLRenderer unless we have
        // a cached result already.
        final GlPreferences glPrefs = GlPreferences.readPreferences(this);
        if (!glPrefs.savedFingerprint.equals(Build.FINGERPRINT) || glPrefs.glRenderer.isEmpty()) {
            GLSurfaceView surfaceView = new GLSurfaceView(this);
            surfaceView.setRenderer(new GLSurfaceView.Renderer() {
                @Override
                public void onSurfaceCreated(GL10 gl10, EGLConfig eglConfig) {
                    // Save the GLRenderer string so we don't need to do this next time
                    glPrefs.glRenderer = gl10.glGetString(GL10.GL_RENDERER);
                    glPrefs.savedFingerprint = Build.FINGERPRINT;
                    glPrefs.writePreferences();

                    LimeLog.info("Fetched GL Renderer: " + glPrefs.glRenderer);

                    runOnUiThread(new Runnable() {
                        @Override
                        public void run() {
                            completeOnCreate();
                        }
                    });
                }

                @Override
                public void onSurfaceChanged(GL10 gl10, int i, int i1) {
                }

                @Override
                public void onDrawFrame(GL10 gl10) {
                }
            });
            setContentView(surfaceView);
        }
        else {
            LimeLog.info("Cached GL Renderer: " + glPrefs.glRenderer);
            completeOnCreate();
        }
    }

    private void completeOnCreate() {
        completeOnCreateCalled = true;

        shortcutHelper = new ShortcutHelper(this);

        UiHelper.setLocale(this);

        // Bind to the computer manager service
        serviceBound = bindService(new Intent(PcView.this, ComputerManagerService.class), serviceConnection,
                Service.BIND_AUTO_CREATE);

        pcGridAdapter = new PcGridAdapter(this, PreferenceConfiguration.readPreferences(this),
                UiHelper.isTouchscreenClient(this) ? this::autoOpenDesktop : null, this::openHost,
                computer -> {
                    if (com.limelight.piulink.MonitorSelection.isSuperScreenPreferred(this, computer.uuid)) {
                        doAppList(computer, false, false, true, 0, true);
                        return;
                    }
                    new TouchDialog(this).setTitle(R.string.pc_super_screen)
                            .setMessage(getString(R.string.privacy_screen_prompt,
                                    com.limelight.piulink.DeviceRemarks.displayName(this, computer)))
                            .setNegativeButton(android.R.string.cancel, null)
                            .setPositiveButton(R.string.pc_super_screen, (dialog, which) -> {
                                com.limelight.piulink.MonitorSelection.setSuperScreenPreferred(this, computer.uuid, true);
                                doAppList(computer, false, false, true, 0, true);
                            }).show();
                },
                computer -> openSavedDesktop(computer, true));
        pcGridAdapter.setDeviceActions(this::showComputerActions);

        initializeViews();
        if (!UiHelper.isTouchscreenClient(this)) {
            android.content.SharedPreferences setup = getSharedPreferences("connection_setup", MODE_PRIVATE);
            if (!setup.getBoolean("introduced", false)) {
                new Thread(() -> {
                    com.limelight.computers.ComputerDatabaseManager database =
                            new com.limelight.computers.ComputerDatabaseManager(getApplicationContext());
                    boolean empty;
                    try { empty = database.getAllComputers().isEmpty(); }
                    finally { database.close(); }
                    runOnUiThread(() -> {
                        if (isFinishing() || isDestroyed()) return;
                        setup.edit().putBoolean("introduced", true).apply();
                        if (empty) startActivity(new Intent(PcView.this,
                                com.limelight.piulink.SetupActivity.class));
                    });
                }, "PiuLink first connection guide").start();
            }
        }
    }

    private void startComputerUpdates() {
        // startPolling() is idempotent: it reports every saved tuple and starts only missing
        // worker threads. Always reattach while foregrounded so a lifecycle race cannot leave an
        // empty grid until the whole app is restarted.
        if (managerBinder != null && inForeground && !pairingInProgress) {
            freezeUpdates = false;
            managerBinder.startPolling(new ComputerManagerListener() {
                @Override
                public void notifyComputerUpdated(final ComputerDetails details) {
                    if (!freezeUpdates) {
                        PcView.this.runOnUiThread(new Runnable() {
                            @Override
                            public void run() {
                                if (!freezeUpdates && inForeground) updateComputer(details);
                            }
                        });

                        // Add a launcher shortcut for this PC (off the main thread to prevent ANRs)
                        if (details.pairState == PairState.PAIRED) {
                            shortcutHelper.createAppViewShortcutForOnlineHost(details);
                        }
                    }
                }
            });
            runningPolling = true;
        }
    }

    private void stopComputerUpdates(boolean wait) {
        freezeUpdates = true;
        if (managerBinder != null) {
            if (!runningPolling) {
                runningPolling = false;
                return;
            }

            managerBinder.stopPolling();

            if (wait) {
                managerBinder.waitForPollingStopped();
            }
        }
        runningPolling = false;
    }

    @Override
    public void onDestroy() {
        pairingCancelled = true;
        cancelMatteDeviceAccess();
        if (matteHome != null) {
            matteHome.dismissPairing();
            matteHome.destroy();
            matteHome = null;
        }
        super.onDestroy();

        managerBinder = null;
        if (serviceBound) unbindService(serviceConnection);
    }

    @Override
    protected void onResume() {
        super.onResume();
        com.limelight.piulink.Announcements announcements = findViewById(R.id.officialAnnouncements);
        if (announcements != null) announcements.refresh();
        openingLibrary = false;
        if (homeTabs != null) homeTabs.refresh();
        if (matteHome != null) {
            matteHome.reloadSettings();
            syncMatteComputers();
        }

        // Display a decoder crash notification if we've returned after a crash
        UiHelper.showDecoderCrashDialog(this);

        inForeground = true;
        openSelectedDesktop();
        processPendingRepair();
        startComputerUpdates();
        if (completeOnCreateCalled) {
            refreshTvContinue();
        }
    }

    @Override
    protected void onPause() {
        super.onPause();

        inForeground = false;
        cancelRouteRequest();
        warmedDisplayRoutes.clear();
        freezeUpdates = true;
        if (managerBinder != null && runningPolling) managerBinder.pauseHomePolling();
        runningPolling = false;
    }

    @Override
    protected void onStop() {
        com.limelight.piulink.MonitorSelection.cancel(this);
        super.onStop();

        Dialog.closeDialogs(this);
        if (connectionAssistantDialog != null) {
            connectionAssistantDialog.dismiss();
            connectionAssistantDialog = null;
        }
    }

    @Override
    public void onCreateContextMenu(ContextMenu menu, View v, ContextMenuInfo menuInfo) {
        stopComputerUpdates(false);

        // Call superclass
        super.onCreateContextMenu(menu, v, menuInfo);
                
        AdapterContextMenuInfo info = (AdapterContextMenuInfo) menuInfo;
        ComputerObject computer = (ComputerObject) pcGridAdapter.getItem(info.position);

        menu.setHeaderTitle(computerMenuTitle(computer));
        populateComputerMenu(menu, computer);
    }

    private String computerMenuTitle(ComputerObject computer) {
        int state = computer.details.state == ComputerDetails.State.ONLINE ? R.string.pcview_menu_header_online :
                computer.details.state == ComputerDetails.State.OFFLINE ? R.string.pcview_menu_header_offline : R.string.pcview_menu_header_unknown;
        return com.limelight.piulink.DeviceRemarks.displayName(this, computer.details) + " · " + getString(state);
    }

    private void showComputerActions(View anchor, ComputerObject computer) {
        stopComputerUpdates(false);
        Menu menu = new android.widget.PopupMenu(this, anchor).getMenu();
        populateComputerMenu(menu, computer);
        com.limelight.utils.TouchActions.show(this, computerMenuTitle(computer), menu, this::computerActionIcon,
                DELETE_ID, this::startComputerUpdates, CONNECTION_METHODS_ID, TERMINAL_ID, TEST_NETWORK_ID,
                UNLOCK_CREDENTIAL_ID, WOL_ID, RESUME_ID, DELETE_ID);
    }

    private int computerActionIcon(int id) {
        switch (id) {
            case CONNECTION_METHODS_ID: return R.drawable.ic_private_network;
            case TERMINAL_ID: return R.drawable.ic_terminal;
            case AUTO_MIC_ID: return R.drawable.ic_stream_mic;
            case FULL_APP_LIST_ID: return R.drawable.ic_computer;
            case REMARK_ID: return android.R.drawable.ic_menu_edit;
            case UNLOCK_CREDENTIAL_ID: return android.R.drawable.ic_lock_lock;
            case DELETE_ID: return android.R.drawable.ic_menu_delete;
            case VIEW_DETAILS_ID: return android.R.drawable.ic_menu_info_details;
            case RESUME_ID: case WOL_ID: return R.drawable.ic_play;
            default: return R.drawable.ic_help;
        }
    }

    private void populateComputerMenu(Menu menu, ComputerObject computer) {
        if (computer.details.uuid != null) menu.add(Menu.NONE, CONNECTION_METHODS_ID, 0, R.string.connection_methods);
        menu.add(Menu.NONE, TERMINAL_ID, 0, R.string.ssh_title);

        if (computer.details.pairState == PairState.PAIRED && computer.details.uuid != null) {
            menu.add(Menu.NONE, AUTO_MIC_ID, 5, R.string.auto_mic_host_setting).setCheckable(true)
                    .setChecked(Game.autoMicEnabled(this, computer.details.uuid));
        }
        if (computer.details.uuid != null &&
                (computer.details.pairState == PairState.PAIRED || computer.details.serverCert != null)) {
            menu.add(Menu.NONE, UNLOCK_CREDENTIAL_ID, 6, R.string.pcview_menu_auto_unlock);
        }

        // Inflate the context menu
        if (computer.details.state == ComputerDetails.State.OFFLINE ||
            computer.details.state == ComputerDetails.State.UNKNOWN) {
            menu.add(Menu.NONE, WOL_ID, 1, getResources().getString(R.string.pcview_menu_send_wol));
            menu.add(Menu.NONE, GAMESTREAM_EOL_ID, 2, getResources().getString(R.string.pcview_menu_eol));
        }
        else if (computer.details.pairState != PairState.PAIRED) {
            if (computer.details.nvidiaServer) {
                menu.add(Menu.NONE, GAMESTREAM_EOL_ID, 2, getResources().getString(R.string.pcview_menu_eol));
            }
        }
        else {
            if (computer.details.runningGameId != 0) {
                menu.add(Menu.NONE, RESUME_ID, 1, getResources().getString(R.string.applist_menu_resume));
                menu.add(Menu.NONE, QUIT_ID, 2, getResources().getString(R.string.applist_menu_quit));
            }

            if (computer.details.nvidiaServer) {
                menu.add(Menu.NONE, GAMESTREAM_EOL_ID, 3, getResources().getString(R.string.pcview_menu_eol));
            }

            menu.add(Menu.NONE, FULL_APP_LIST_ID, 4, getResources().getString(R.string.pcview_menu_app_list));
            menu.add(Menu.NONE, UNPAIR_ID, 4, getResources().getString(R.string.pcview_menu_unpair_pc));
        }

        menu.add(Menu.NONE, TEST_NETWORK_ID, 5, getResources().getString(R.string.pcview_menu_connection_assistant));
        if (computer.details.uuid != null) {
            menu.add(Menu.NONE, REMARK_ID, 6, getResources().getString(R.string.pcview_menu_set_remark));
        }
        menu.add(Menu.NONE, DELETE_ID, 7, getResources().getString(R.string.pcview_menu_delete_pc));
        menu.add(Menu.NONE, VIEW_DETAILS_ID, 8, getResources().getString(R.string.pcview_menu_details));
        final int runningId = computer.details.runningGameId;
        for (int i = 0; i < menu.size(); i++) {
            menu.getItem(i).setOnMenuItemClickListener(item -> handleComputerAction(item, computer, runningId));
        }
    }

    @Override
    public void onContextMenuClosed(Menu menu) {
        // For some reason, this gets called again _after_ onPause() is called on this activity.
        // startComputerUpdates() manages this and won't actual start polling until the activity
        // returns to the foreground.
        startComputerUpdates();
    }

    private void doPair(final ComputerDetails computer) {
        doPair(computer, true);
    }

    private void openDeviceAccessPairing(ComputerDetails computer) {
        startActivityForResult(new Intent(this, AddComputerManually.class)
                .putExtra(AddComputerManually.EXTRA_AUTO_ADD_HOST, computer.activeAddress.toString())
                .putExtra(AddComputerManually.EXTRA_EXPECTED_HOST, computer.uuid), REQUEST_DESKTOP_ROUTE);
        com.limelight.piulink.PiuLinkTransitions.applyForward(this);
    }

    private void doPair(final ComputerDetails computer, boolean announcePairing) {
        if (computer.deviceAccessRequired) {
            if (computer.state != ComputerDetails.State.ONLINE || computer.activeAddress == null) {
                showConnectionAssistant(computer);
                return;
            }
            if (matteHome != null && matteHome.isPageLoaded()) {
                startMatteDeviceAccess(computer);
            } else {
                openDeviceAccessPairing(computer);
            }
            return;
        }
        if (computer.state == ComputerDetails.State.OFFLINE || computer.activeAddress == null) {
            Toast.makeText(PcView.this, getResources().getString(R.string.pair_pc_offline), Toast.LENGTH_SHORT).show();
            return;
        }
        if (managerBinder == null) {
            Toast.makeText(PcView.this, getResources().getString(R.string.error_manager_not_running), Toast.LENGTH_LONG).show();
            return;
        }

        if (pairingInProgress) return;
        final ComputerManagerService.ComputerManagerBinder pairingBinder = managerBinder;
        pairingInProgress = true;
        pairingCancelled = false;
        stopComputerUpdates(false);
        if (announcePairing) {
            Toast.makeText(PcView.this, getResources().getString(R.string.pairing), Toast.LENGTH_SHORT).show();
        }
        new Thread(new Runnable() {
            @Override
            public void run() {
                NvHTTP httpConn = null;
                String message;
                boolean success = false;
                boolean requiresDeviceAccess = false;
                String failureReason = "unknown";
                int failureCode = 0;
                try {
                    // Stop updates and wait while pairing
                    pairingBinder.waitForPollingStopped();
                    if (pairingCancelled) throw new java.io.InterruptedIOException("Pairing cancelled");

                    httpConn = new NvHTTP(ServerHelper.getCurrentAddressFromComputer(computer),
                            computer.httpsPort, pairingBinder.getUniqueId(),
                            computer.pairState == PairState.PAIRED ? computer.serverCert : null,
                            PlatformBinding.getCryptoProvider(PcView.this));
                    boolean boundToLocalNetwork = NetHelper.bindToDirectLocalNetwork(PcView.this, httpConn,
                            ServerHelper.getCurrentAddressFromComputer(computer).address);
                    boolean alreadyPaired;
                    try {
                        alreadyPaired = httpConn.getPairState() == PairState.PAIRED;
                    } catch (IOException | XmlPullParserException staleCertificateFailure) {
                        if (boundToLocalNetwork &&
                                NetHelper.isNetworkBindingDenied(staleCertificateFailure)) {
                            // Some Android vendor/VPN combinations expose the Wi-Fi underlay but
                            // reject Network-bound sockets with EPERM. Polling already retries this
                            // way so the PIN handshake can proceed.
                            LimeLog.warning("Direct network binding was denied while pairing " +
                                    ServerHelper.getCurrentAddressFromComputer(computer) +
                                    "; retrying through the Android default route");
                            httpConn = new NvHTTP(ServerHelper.getCurrentAddressFromComputer(computer),
                                    computer.httpsPort, pairingBinder.getUniqueId(), null,
                                    PlatformBinding.getCryptoProvider(PcView.this));
                            // The bound request may have failed before it could determine whether
                            // the saved certificate is still current. Start from public HTTP so a
                            // reinstalled Host can start a new PIN handshake.
                            alreadyPaired = false;
                        }
                        else if (computer.serverCert == null) {
                            throw staleCertificateFailure;
                        }
                        else {
                            // A Host reinstall or engine certificate rotation invalidates the old
                            // pin. Retry discovery without it so this action repairs pairing instead
                            // of failing before the new handshake starts.
                            httpConn = new NvHTTP(ServerHelper.getCurrentAddressFromComputer(computer),
                                    computer.httpsPort, pairingBinder.getUniqueId(), null,
                                    PlatformBinding.getCryptoProvider(PcView.this));
                            NetHelper.bindToDirectLocalNetwork(PcView.this, httpConn,
                                    ServerHelper.getCurrentAddressFromComputer(computer).address);
                            alreadyPaired = false;
                        }
                    }
                    if (alreadyPaired) {
                        // Don't display any toast, but open the app list
                        message = null;
                        success = true;
                    }
                    else {
                        final String serverInfo = httpConn.getServerInfo(true);
                        requiresDeviceAccess = NvHTTP.requiresDeviceAccess(serverInfo);
                        if (requiresDeviceAccess) {
                            message = null;
                        } else {
                            failureReason = "device_access_required";
                            message = getString(R.string.device_access_required_upgrade);
                        }
                    }
                } catch (UnknownHostException e) {
                    failureReason = "dns";
                    message = getResources().getString(R.string.error_unknown_host);
                } catch (FileNotFoundException e) {
                    failureReason = "offline";
                    message = getResources().getString(R.string.error_404);
                } catch (com.limelight.nvstream.http.HostHttpResponseException e) {
                    failureCode = e.getErrorCode();
                    failureReason = DiagnosticReport.connectionReason(e);
                    if (failureCode == 429) message = getString(R.string.pair_busy_retry);
                    else if (failureCode == 401 || failureCode == 403) message = getString(R.string.pair_host_rejected, failureCode);
                    else message = e.getLocalizedMessage();
                } catch (XmlPullParserException | IOException e) {
                    failureReason = DiagnosticReport.connectionReason(e);
                    message = e.getLocalizedMessage();
                } catch (RuntimeException invalidReply) {
                    LimeLog.warning("Pairing stopped: " + invalidReply.getClass().getSimpleName());
                    message = getString(R.string.pair_fail);
                }

                // The touch library checks file access in parallel with opening the desktop.
                // Other client layouts do not have that entry point.
                if (success && !UiHelper.isTouchscreenClient(PcView.this)) {
                    try {
                        FileTransferClient.bootstrap(PcView.this,
                                ServerHelper.getCurrentAddressFromComputer(computer).address, computer);
                    } catch (Exception transferError) {
                        LimeLog.warning("File transfer bootstrap after pairing failed: " +
                                transferError.getClass().getSimpleName());
                    }
                }

                final String toastMessage = message;
                if (!success && !requiresDeviceAccess && !pairingCancelled)
                    DiagnosticReport.connection(PcView.this, "pair", failureReason, failureCode, null, toastMessage);
                final boolean toastSuccess = success;
                final boolean openAuthorization = requiresDeviceAccess;
                runOnUiThread(new Runnable() {
                    @Override
                    public void run() {
                        pairingInProgress = false;
                        if (pairingCancelled || isFinishing() || isDestroyed() || !inForeground) {
                            if (!isFinishing() && !isDestroyed()) startComputerUpdates();
                            return;
                        }
                        if (toastMessage != null) {
                            Toast.makeText(PcView.this, toastMessage, Toast.LENGTH_LONG).show();
                        }

                        if (openAuthorization) {
                            if (matteHome != null && matteHome.isPageLoaded() && computer.activeAddress != null) {
                                startMatteDeviceAccess(computer);
                            } else {
                                openDeviceAccessPairing(computer);
                            }
                        } else if (toastSuccess) {
                            // Launch desktop directly after a successful pairing attempt (no standalone app grid page)
                            doAppList(computer, true, false, true);
                        }
                        else {
                            // Start polling again if we're still in the foreground
                            startComputerUpdates();
                        }
                    }
                });
            }
        }).start();
    }

    private void doWakeOnLan(final ComputerDetails computer) {
        if (computer.state == ComputerDetails.State.ONLINE) {
            Toast.makeText(PcView.this, getResources().getString(R.string.wol_pc_online), Toast.LENGTH_SHORT).show();
            return;
        }

        if (computer.macAddress == null) {
            Toast.makeText(PcView.this, getResources().getString(R.string.wol_no_mac), Toast.LENGTH_SHORT).show();
            return;
        }

        new Thread(new Runnable() {
            @Override
            public void run() {
                String message;
                try {
                    WakeOnLanSender.sendWolPacket(PcView.this, computer);
                    message = getResources().getString(R.string.wol_waking_msg);
                } catch (IOException e) {
                    message = getResources().getString(R.string.wol_fail);
                }

                final String toastMessage = message;
                runOnUiThread(new Runnable() {
                    @Override
                    public void run() {
                        Toast.makeText(PcView.this, toastMessage, Toast.LENGTH_LONG).show();
                    }
                });
            }
        }).start();
    }

    private void retryComputer(final ComputerDetails computer) {
        if (managerBinder == null) {
            Toast.makeText(PcView.this, getResources().getString(R.string.error_manager_not_running), Toast.LENGTH_LONG).show();
            return;
        }

        managerBinder.invalidateStateForComputer(computer.uuid);
        startComputerUpdates();
        Toast.makeText(PcView.this, R.string.connection_checking_again, Toast.LENGTH_SHORT).show();
    }

    private void showConnectionAssistant(final ComputerDetails computer) {
        if (connectionAssistantDialog != null) {
            connectionAssistantDialog.dismiss();
        }

        connectionAssistantDialog = ConnectionAssistantDialog.show(this, computer,
                new ConnectionAssistantDialog.Listener() {
                    @Override
                    public void onRetry() {
                        retryComputer(computer);
                    }

                    @Override
                    public void onWake() {
                        doWakeOnLan(computer);
                    }

                    @Override
                    public void onPair() {
                        doPair(computer);
                    }

                    @Override
                    public void onOpenLibrary() {
                        doAppList(computer, false, false, true);
                    }

                    @Override
                    public void onOpenPrivateNetwork() {
                        TailscaleLauncher.openAppOrPlayStore(PcView.this);
                    }

                    @Override
                    public void onNetworkTest() {
                        ServerHelper.doNetworkTest(PcView.this);
                    }
                });
    }

    private void doUnpair(final ComputerDetails computer) {
        if (managerBinder == null) {
            Toast.makeText(PcView.this, getResources().getString(R.string.error_manager_not_running), Toast.LENGTH_LONG).show();
            return;
        }
        if (computer.state == ComputerDetails.State.OFFLINE || computer.activeAddress == null) {
            removeComputer(computer);
            Toast.makeText(PcView.this,
                    getResources().getString(R.string.error_pc_offline) + " (" + getResources().getString(R.string.unpair_cleared_locally) + ")",
                    Toast.LENGTH_LONG).show();
            return;
        }

        Toast.makeText(PcView.this, getResources().getString(R.string.unpairing), Toast.LENGTH_SHORT).show();
        new Thread(new Runnable() {
            @Override
            public void run() {
                NvHTTP httpConn;
                String message;
                boolean clearLocalState = false;
                try {
                    httpConn = new NvHTTP(ServerHelper.getCurrentAddressFromComputer(computer),
                            computer.httpsPort, managerBinder.getUniqueId(), computer.serverCert,
                            PlatformBinding.getCryptoProvider(PcView.this));
                    NetHelper.bindToDirectLocalNetwork(PcView.this, httpConn,
                            ServerHelper.getCurrentAddressFromComputer(computer).address);
                    if (httpConn.getPairState() == PairingManager.PairState.PAIRED) {
                        httpConn.unpair();
                        if (httpConn.getPairState() == PairingManager.PairState.NOT_PAIRED) {
                            com.limelight.piulink.access.DeviceAccessFlow.forget(PcView.this, computer.uuid);
                            com.limelight.piulink.access.RememberedPasswordStore.clear(PcView.this, computer.uuid);
                            ComputerManagerService.clearPairingForComputer(computer.uuid);
                            message = getResources().getString(R.string.unpair_success);
                        }
                        else {
                            message = getResources().getString(R.string.unpair_fail);
                            clearLocalState = true;
                        }
                    }
                    else {
                        message = getResources().getString(R.string.unpair_error);
                        clearLocalState = true;
                    }
                } catch (UnknownHostException e) {
                    message = getResources().getString(R.string.error_unknown_host);
                    clearLocalState = true;
                } catch (FileNotFoundException e) {
                    message = getResources().getString(R.string.error_404);
                    clearLocalState = true;
                } catch (XmlPullParserException | IOException e) {
                    message = e.getMessage() != null && !e.getMessage().isEmpty()
                            ? e.getMessage()
                            : getResources().getString(R.string.unpair_fail);
                    clearLocalState = true;
                    LimeLog.warning("PcView unpair failed: " + e.getClass().getSimpleName() + ": " + e.getMessage());
                }

                final String toastMessage = clearLocalState
                        ? message + " (" + getResources().getString(R.string.unpair_cleared_locally) + ")"
                        : message;
                final boolean shouldClearLocal = clearLocalState;
                runOnUiThread(new Runnable() {
                    @Override
                    public void run() {
                        if (shouldClearLocal && managerBinder != null) {
                            removeComputer(computer);
                        }
                        Toast.makeText(PcView.this, toastMessage, Toast.LENGTH_LONG).show();
                    }
                });
            }
        }).start();
    }

    private void doAppList(ComputerDetails computer, boolean newlyPaired, boolean showHiddenGames) {
        doAppList(computer, newlyPaired, showHiddenGames, false);
    }

    private void doAppList(ComputerDetails computer, boolean newlyPaired, boolean showHiddenGames, boolean openDesktop) {
        doAppList(computer, newlyPaired, showHiddenGames, openDesktop, 0);
    }

    private void doAppList(ComputerDetails computer, boolean newlyPaired, boolean showHiddenGames,
                           boolean openDesktop, int tvAppId) {
        boolean superScreen = openDesktop && com.limelight.piulink.MonitorSelection.isSuperScreenPreferred(this, computer.uuid);
        doAppList(computer, newlyPaired, showHiddenGames, openDesktop, tvAppId, superScreen);
    }

    private void doAppList(ComputerDetails computer, boolean newlyPaired, boolean showHiddenGames,
                           boolean openDesktop, int tvAppId, boolean superScreen) {
        if (openingLibrary) return;
        if (computer.state == ComputerDetails.State.OFFLINE) {
            Toast.makeText(PcView.this, getResources().getString(R.string.error_pc_offline), Toast.LENGTH_SHORT).show();
            return;
        }
        if (managerBinder == null) {
            Toast.makeText(PcView.this, getResources().getString(R.string.error_manager_not_running), Toast.LENGTH_LONG).show();
            return;
        }

        if (openDesktop && !UiHelper.isTelevision(this)) {
            launchDesktopDirectly(computer, superScreen);
            return;
        }

        Intent i = new Intent(this, AppView.class);
        i.putExtra(AppView.NAME_EXTRA, computer.name);
        i.putExtra(AppView.UUID_EXTRA, computer.uuid);
        i.putExtra(AppView.NEW_PAIR_EXTRA, newlyPaired);
        i.putExtra(AppView.SHOW_HIDDEN_APPS_EXTRA, showHiddenGames);
        if (tvAppId > 0) i.putExtra(AppView.TV_CONTINUE_ID, tvAppId);
        if (openDesktop) {
            i.putExtra(AppView.OPEN_DESKTOP, true);
            i.putExtra(Game.EXTRA_SUPER_SCREEN, superScreen);
            i.putExtra(AppView.DESKTOP_TAP_TIME, android.os.SystemClock.elapsedRealtime());
        }
        openingLibrary = true;
        try { startActivity(i); }
        catch (RuntimeException error) { openingLibrary = false; throw error; }
    }

    private void launchDesktopDirectly(final ComputerDetails computer, final boolean superScreen) {
        final ComputerManagerService.ComputerManagerBinder binder = managerBinder;
        if (binder == null) {
            Toast.makeText(PcView.this, getResources().getString(R.string.error_manager_not_running), Toast.LENGTH_LONG).show();
            return;
        }
        final long launchGeneration = ++directLaunchGeneration;
        openingLibrary = true;
        if (matteHome != null && matteHome.isPageLoaded()) {
            matteHome.setConnectingState(true, getString(R.string.invite_preparing), computer.uuid);
        }
        Thread request = new Thread(() -> {
            Thread currentThread = Thread.currentThread();
            com.limelight.nvstream.http.NvApp target = null;
            String errorText = null;
            boolean choosePublishedApp = false;
            boolean certRejected = false;
            try {
                if (currentThread.isInterrupted() || directLaunchGeneration != launchGeneration) return;
                com.limelight.nvstream.http.ComputerDetails.AddressTuple endpoint =
                        ServerHelper.getCurrentAddressFromComputer(computer);
                final String endpointAddress = (endpoint != null && endpoint.address != null) ? endpoint.address : null;
                if (endpointAddress != null) {
                    com.limelight.piulink.MonitorSelection.warmInventory(PcView.this, computer.uuid, endpointAddress);
                    com.limelight.piulink.access.DeviceAccessFlow.warmLaunchPermit(
                            PcView.this, computer.uuid, endpointAddress);
                }
                if (currentThread.isInterrupted() || directLaunchGeneration != launchGeneration) return;
                int runningId = computer.runningGameId;
                java.util.List<com.limelight.nvstream.http.NvApp> apps = null;
                try {
                    String cachedRaw = com.limelight.utils.CacheHelper.readInputStreamToString(
                            com.limelight.utils.CacheHelper.openCacheFileForInput(getCacheDir(), "applist", computer.uuid));
                    java.util.List<com.limelight.nvstream.http.NvApp> cachedApps =
                            com.limelight.nvstream.http.NvHTTP.getAppListByReader(new java.io.StringReader(cachedRaw));
                    if (cachedApps != null && !cachedApps.isEmpty()) {
                        if (runningId != 0) {
                            for (com.limelight.nvstream.http.NvApp app : cachedApps) {
                                if (app.getAppId() == runningId) {
                                    apps = cachedApps;
                                    break;
                                }
                            }
                        } else {
                            for (com.limelight.nvstream.http.NvApp app : cachedApps) {
                                if (app.hasDesktopName()) {
                                    apps = cachedApps;
                                    break;
                                }
                            }
                        }
                    }
                } catch (Exception ignored) {
                }
                if (currentThread.isInterrupted() || directLaunchGeneration != launchGeneration) return;
                if (apps != null && endpointAddress != null) {
                    String warmRejection = com.limelight.piulink.access.DeviceAccessFlow
                            .awaitWarmAuthRejection(computer.uuid, endpointAddress, 1200L);
                    if (warmRejection != null) {
                        LimeLog.warning("launchDesktopDirectly blocked cached applist due to auth rejection: " + warmRejection);
                        com.limelight.utils.CacheHelper.deleteCacheFile(getCacheDir(), "applist", computer.uuid);
                        com.limelight.piulink.access.DeviceAccessFlow.clearWarmAuthRejection(computer.uuid);
                        com.limelight.piulink.access.DeviceAccessFlow.clearPermit(computer.uuid);
                        apps = null;
                        certRejected = true;
                        errorText = getString(R.string.pair_cert_rejected);
                    }
                }
                if (currentThread.isInterrupted() || directLaunchGeneration != launchGeneration) return;
                if (apps == null && !certRejected) {
                    com.limelight.nvstream.http.NvHTTP http = new com.limelight.nvstream.http.NvHTTP(
                            endpoint,
                            computer.httpsPort, binder.getUniqueId(), computer.serverCert,
                            PlatformBinding.getCryptoProvider(PcView.this));
                    NetHelper.bindToDirectLocalNetwork(PcView.this, http, endpoint.address);
                    String raw = http.getAppListRaw();
                    apps = com.limelight.nvstream.http.NvHTTP.getAppListByReader(new java.io.StringReader(raw));
                    if (apps != null && !apps.isEmpty()) {
                        try (java.io.OutputStream out =
                                com.limelight.utils.CacheHelper.openCacheFileForOutput(getCacheDir(), "applist", computer.uuid)) {
                            com.limelight.utils.CacheHelper.writeStringToOutputStream(out, raw);
                        } catch (Exception ignored) {
                        }
                    }
                }
                if (currentThread.isInterrupted() || directLaunchGeneration != launchGeneration) return;
                if (runningId != 0 && apps != null) {
                    for (com.limelight.nvstream.http.NvApp app : apps) {
                        if (app.getAppId() == runningId) {
                            target = app;
                            break;
                        }
                    }
                }
                if (target == null && apps != null && !apps.isEmpty()) {
                    target = AppView.findPublishedDesktop(apps, AppView.readHiddenAppIds(this, computer.uuid));
                    choosePublishedApp = target == null;
                }
                if (target == null && !certRejected) {
                    errorText = getString(R.string.pc_desktop_unavailable);
                }
            } catch (Exception e) {
                if (currentThread.isInterrupted() || directLaunchGeneration != launchGeneration) return;
                LimeLog.warning("launchDesktopDirectly failed: " + e.getMessage());
                if (com.limelight.nvstream.http.NvHTTP.isClientCertRejected(e)) {
                    com.limelight.utils.CacheHelper.deleteCacheFile(getCacheDir(), "applist", computer.uuid);
                    com.limelight.piulink.access.DeviceAccessFlow.clearPermit(computer.uuid);
                    certRejected = true;
                    errorText = getString(R.string.pair_cert_rejected);
                } else {
                    errorText = e.getLocalizedMessage() != null && !e.getLocalizedMessage().isEmpty()
                            ? e.getLocalizedMessage()
                            : getString(R.string.pc_desktop_unavailable);
                }
            }
            if (currentThread.isInterrupted() || directLaunchGeneration != launchGeneration) return;
            final com.limelight.nvstream.http.NvApp launchTarget = target;
            final String failure = errorText;
            final boolean showLibrary = choosePublishedApp;
            final boolean repairNeeded = certRejected;
            runOnUiThread(() -> {
                if (directLaunchGeneration != launchGeneration || directLaunchRequest != currentThread) return;
                directLaunchRequest = null;
                openingLibrary = false;
                if (matteHome != null && matteHome.isPageLoaded()) {
                    matteHome.setConnectingState(false, "", computer.uuid);
                }
                if (!inForeground || isFinishing() || isDestroyed()) return;
                if (repairNeeded) {
                    Toast.makeText(PcView.this, R.string.pair_cert_rejected_repairing, Toast.LENGTH_LONG).show();
                    doPair(computer);
                    return;
                }
                if (showLibrary) {
                    Toast.makeText(PcView.this, R.string.pc_choose_desktop, Toast.LENGTH_LONG).show();
                    doAppList(computer, false, false);
                    return;
                }
                if (launchTarget == null) {
                    Toast.makeText(PcView.this, failure != null ? failure : getString(R.string.pc_desktop_unavailable), Toast.LENGTH_LONG).show();
                    return;
                }
                ComputerManagerService.ComputerManagerBinder activeBinder = managerBinder;
                if (activeBinder == null) return;
                ServerHelper.doStart(PcView.this, launchTarget, computer, activeBinder, superScreen, 0, intent -> {
                    if (directLaunchGeneration != launchGeneration || !inForeground || isFinishing() || isDestroyed()) {
                        String prepId = intent.getStringExtra(Game.EXTRA_DISPLAY_PREPARATION);
                        String prepHost = intent.getStringExtra(Game.EXTRA_HOST);
                        if (prepId != null && prepHost != null) {
                            com.limelight.piulink.MonitorSelection.release(PcView.this, computer.uuid, prepHost, prepId);
                        }
                        return;
                    }
                    stopComputerUpdates(false);
                    startActivity(intent);
                });
            });
        }, "PiuLink direct desktop launch");
        directLaunchRequest = request;
        request.start();
    }

    private boolean handleComputerAction(MenuItem item, ComputerObject computer, int runningId) {
        switch (item.getItemId()) {
            case AUTO_MIC_ID:
                Game.setAutoMicrophone(this, computer.details.uuid, !item.isChecked());
                return true;
            case CONNECTION_METHODS_ID:
                openRoutePicker(computer.details);
                return true;
            case TERMINAL_ID:
                openTerminal(computer.details);
                return true;

            case UNPAIR_ID:
                doUnpair(computer.details);
                return true;

            case WOL_ID:
                doWakeOnLan(computer.details);
                return true;

            case DELETE_ID:
                if (ActivityManager.isUserAMonkey()) {
                    LimeLog.info("Ignoring delete PC request from monkey");
                    return true;
                }
                UiHelper.displayDeletePcConfirmationDialog(this, computer.details, new Runnable() {
                    @Override
                    public void run() {
                        if (managerBinder == null) {
                            Toast.makeText(PcView.this, getResources().getString(R.string.error_manager_not_running), Toast.LENGTH_LONG).show();
                            return;
                        }
                        removeComputer(computer.details);
                    }
                }, null);
                return true;

            case FULL_APP_LIST_ID:
                doAppList(computer.details, false, true);
                return true;

            case RESUME_ID:
                if (managerBinder == null) {
                    Toast.makeText(PcView.this, getResources().getString(R.string.error_manager_not_running), Toast.LENGTH_LONG).show();
                    return true;
                }

                ServerHelper.doStart(this, new NvApp("app", runningId, false), computer.details, managerBinder);
                return true;

            case QUIT_ID:
                if (managerBinder == null) {
                    Toast.makeText(PcView.this, getResources().getString(R.string.error_manager_not_running), Toast.LENGTH_LONG).show();
                    return true;
                }

                // Display a confirmation dialog first
                UiHelper.displayQuitConfirmationDialog(this, new Runnable() {
                    @Override
                    public void run() {
                        ServerHelper.doQuit(PcView.this, computer.details,
                                new NvApp("app", runningId, false), managerBinder, null);
                    }
                }, null);
                return true;

            case VIEW_DETAILS_ID:
                Dialog.displayResult(PcView.this, getResources().getString(R.string.title_details), computer.details.toString());
                return true;

            case REMARK_ID:
                showRemarkDialog(computer.details);
                return true;

            case UNLOCK_CREDENTIAL_ID:
                showAutoUnlockDialog(computer.details);
                return true;

            case TEST_NETWORK_ID:
                showConnectionAssistant(computer.details);
                return true;

            case GAMESTREAM_EOL_ID:
                HelpLauncher.launchGameStreamEolFaq(PcView.this);
                return true;

            default:
                return false;
        }
    }
    
    private void showRemarkDialog(final ComputerDetails details) {
        if (details == null || details.uuid == null) return;
        final android.widget.EditText input = new android.widget.EditText(this);
        input.setSingleLine(true);
        input.setHint(details.name);
        input.setText(com.limelight.piulink.DeviceRemarks.get(this, details.uuid));
        input.setSelection(input.getText().length());
        int pad = Math.round(20 * getResources().getDisplayMetrics().density);
        android.widget.FrameLayout container = new android.widget.FrameLayout(this);
        container.setPadding(pad, pad / 2, pad, 0);
        container.addView(input);
        new android.app.AlertDialog.Builder(this)
                .setTitle(R.string.pcview_menu_set_remark)
                .setView(container)
                .setPositiveButton(android.R.string.ok, (d, w) -> {
                    com.limelight.piulink.DeviceRemarks.set(this, details.uuid, input.getText().toString());
                    pcGridAdapter.notifyDataSetChanged();
                })
                .setNeutralButton(R.string.pcview_remark_reset, (d, w) -> {
                    com.limelight.piulink.DeviceRemarks.remove(this, details.uuid);
                    pcGridAdapter.notifyDataSetChanged();
                })
                .setNegativeButton(android.R.string.cancel, null)
                .show();
    }

    private void showAutoUnlockDialog(final ComputerDetails details) {
        com.limelight.preferences.AutoUnlockDialog.show(this, details, null);
    }

    private void removeComputer(ComputerDetails details) {
        if (details == null || details.uuid == null) return;
        managerBinder.removeComputer(details);
        com.limelight.piulink.DesktopCover.remove(this, details.uuid);
        com.limelight.piulink.DeviceRemarks.remove(this, details.uuid);
        com.limelight.preferences.UnlockCredentialStore.clear(this, details.uuid);
        com.limelight.preferences.HostStreamPreferences.clearHost(this, details.uuid);
        com.limelight.piulink.access.DeviceAccessFlow.forget(this, details.uuid);
        com.limelight.piulink.access.RememberedPasswordStore.clear(this, details.uuid);
        warmedDisplayRoutes.entrySet().removeIf(entry -> details.uuid.equalsIgnoreCase(entry.getKey()));

        new DiskAssetLoader(this).deleteAssetsForComputer(details.uuid);

        // Delete hidden games preference value
        getSharedPreferences(AppView.HIDDEN_APPS_PREF_FILENAME, MODE_PRIVATE)
                .edit()
                .remove(details.uuid)
                .apply();

        for (int i = 0; i < pcGridAdapter.getCount(); i++) {
            ComputerObject computer = (ComputerObject) pcGridAdapter.getItem(i);

            if (details.equals(computer.details) ||
                    (details.uuid != null && details.uuid.equalsIgnoreCase(computer.details.uuid))) {
                // Disable or delete shortcuts referencing this PC
                shortcutHelper.disableComputerShortcut(details,
                        getResources().getString(R.string.scut_deleted_pc));

                pcGridAdapter.removeComputer(computer);
                if (tvContinue != null) {
                    TvLastSession.forget(this, details.uuid);
                    refreshTvContinue();
                }
                pcGridAdapter.notifyDataSetChanged();

                if (pcGridAdapter.getCount() == 0 && noPcFoundLayout != null) {
                    // Show the "Discovery in progress" view
                    noPcFoundLayout.setVisibility(View.VISIBLE);
                }

                break;
            }
        }
        syncMatteComputers();
        String removedText = getString(R.string.device_removed_toast);
        if (matteHome != null) {
            if (details.uuid.equalsIgnoreCase(matteHome.getConnectingUuid())) {
                matteHome.setConnectingState(false, "", "");
            }
            matteHome.showToast(removedText);
        } else {
            Toast.makeText(this, removedText, Toast.LENGTH_SHORT).show();
        }
    }
    
    private void updateComputer(ComputerDetails details) {
        if (details.state == ComputerDetails.State.ONLINE && details.pairState == PairState.PAIRED && details.serverCert != null &&
                details.activeAddress != null && (com.limelight.piulink.NetworkPathClassifier.classify(
                    details.activeAddress.address) == com.limelight.piulink.NetworkPathClassifier.Path.TAILSCALE_MANAGED ||
                    com.limelight.computers.DirectInviteTunnel.isEndpoint(details.activeAddress.address))) {
            String address = details.activeAddress.address;
            if (!address.equals(warmedDisplayRoutes.put(details.uuid, address))) {
                com.limelight.piulink.MonitorSelection.warmInventory(this, details.uuid, address);
                if (managerBinder != null) managerBinder.warmDesktopEntry(details);
            }
        } else {
            warmedDisplayRoutes.remove(details.uuid);
        }
        ComputerObject existingEntry = null;

        for (int i = 0; i < pcGridAdapter.getCount(); i++) {
            ComputerObject computer = (ComputerObject) pcGridAdapter.getItem(i);

            // Check if this is the same computer by UUID or pinned server certificate
            if ((details.uuid != null && details.uuid.equalsIgnoreCase(computer.details.uuid)) ||
                    (details.serverCert != null && details.serverCert.equals(computer.details.serverCert))) {
                existingEntry = computer;
                break;
            }
        }

        if (existingEntry != null) {
            // Replace the information in the existing entry
            existingEntry.details = details;
            pcGridAdapter.sortList();
        }
        else {
            // Add a new entry
            pcGridAdapter.addComputer(new ComputerObject(details));

            // Remove the "Discovery in progress" view
            if (noPcFoundLayout != null) {
                noPcFoundLayout.setVisibility(View.INVISIBLE);
            }
        }

        // Notify the view that the data has changed
        pcGridAdapter.notifyDataSetChanged();
        refreshTvContinue();
        syncMatteComputers();
    }

    private void refreshTvContinue() {
        if (tvContinue == null) return;
        TvLastSession last = TvLastSession.read(this);
        ComputerDetails target = null;
        for (int i = 0; i < pcGridAdapter.getCount(); i++) {
            ComputerDetails pc = ((ComputerObject) pcGridAdapter.getItem(i)).details;
            if (TvLastSession.isHomeHost(last.host, pc.uuid, pcGridAdapter.getCount())) {
                target = pc;
                break;
            }
        }
        if (target == null) {
            tvContinue.setVisibility(View.GONE);
            return;
        }
        final ComputerDetails pc = target;
        boolean newlyVisible = tvContinue.getVisibility() != View.VISIBLE;
        TvLastSession.HomeAction action = TvLastSession.homeAction(pc.state, pc.serverCert != null, pc.pairState);
        String pcDisplayName = com.limelight.piulink.DeviceRemarks.displayName(this, pc);
        String label;
        if (action == TvLastSession.HomeAction.CONTINUE) {
            java.util.List<Integer> previous = last.appId > 0 ? java.util.Collections.emptyList()
                    : AppView.readRecentApps(this, pc.uuid);
            int appId = previous.isEmpty() ? last.appId : Math.max(0, previous.get(0));
            label = appId > 0 ? getString(R.string.tv_continue_app,
                    last.appName.isEmpty() ? getString(R.string.tv_last_app) : last.appName, pcDisplayName)
                    : getString(R.string.tv_open_desktop, pcDisplayName);
            tvContinue.setOnClickListener(v -> doAppList(pc, false, false, appId == 0, appId));
        } else {
            int text;
            switch (action) {
                case OFFLINE: text = R.string.tv_host_offline; break;
                case PAIR: text = R.string.tv_host_pairing; break;
                default: text = R.string.tv_host_checking; break;
            }
            label = getString(text, pcDisplayName);
            tvContinue.setOnClickListener(v -> showConnectionAssistant(pc));
        }
        if (!android.text.TextUtils.equals(label, tvContinue.getText())) tvContinue.setText(label);
        tvContinue.setVisibility(View.VISIBLE);
        if (newlyVisible && !homeInteracted && tvContinue.isShown()) tvContinue.requestFocus();
    }

    @Override
    public int getAdapterFragmentLayoutId() {
        return R.layout.pc_grid_view;
    }

    @Override
    public void receiveAbsListView(AbsListView listView) {
        if (UiHelper.isTouchscreenClient(this)) {
            ((android.widget.GridView) listView).setNumColumns(1);
            listView.setPadding(0, 0, 0, listView.getPaddingBottom());
        }
        listView.setAdapter(pcGridAdapter);
        listView.setOnItemClickListener(new OnItemClickListener() {
            @Override
            public void onItemClick(AdapterView<?> arg0, View arg1, int pos,
                                    long id) {
                ComputerObject computer = (ComputerObject) pcGridAdapter.getItem(pos);
                if (UiHelper.isTouchscreenClient(PcView.this)) autoOpenDesktop(computer.details);
                else openHost(computer.details);
            }
        });
        UiHelper.applyStatusBarPadding(listView);
        if (UiHelper.isTouchscreenClient(this)) {
            listView.setOnItemLongClickListener((parent, view, pos, id) -> {
                showComputerActions(view, (ComputerObject) pcGridAdapter.getItem(pos));
                return true;
            });
        } else registerForContextMenu(listView);
    }

    private void openHost(ComputerDetails computer) {
        if (computer.state != ComputerDetails.State.ONLINE) {
            showConnectionAssistant(computer);
        } else if (computer.pairState != PairState.PAIRED) {
            doPair(computer);
        } else {
            // A persisted client certificate is the durable proof of pairing. Do not run
            // the pairing protocol merely to open a saved Host: a transient HTTPS probe
            // failure would fall back to trusted auto-pair and show "Pairing" on every
            // application restart. Authenticated app-list/launch requests remain protected
            // by this pin; the explicit Pair action is the repair path after a Host reset.
            doAppList(computer, false, false, true);
        }
    }

    private void openTerminal(ComputerDetails computer) {
        ComputerDetails.AddressTuple address = computer.activeAddress != null ? computer.activeAddress :
            computer.manualAddress != null ? computer.manualAddress : computer.localAddress != null ?
            computer.localAddress : computer.remoteAddress;
        if (computer.pairState == PairState.PAIRED && computer.serverCert != null && address != null) {
            com.limelight.piulink.ssh.ComputerSsh.openSsh(this, computer, false);
            return;
        }
        Intent intent = new Intent(this, com.limelight.piulink.ssh.TerminalHub.class);
        if (address != null) intent.putExtra("host", address.address);
        startActivity(intent);
        com.limelight.piulink.PiuLinkTransitions.applyForward(this);
    }

    private void configureMatteEdgeToEdge() {
        android.view.Window window = getWindow();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            window.getAttributes().layoutInDisplayCutoutMode =
                    android.view.WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
        }
        androidx.core.view.WindowCompat.setDecorFitsSystemWindows(window, false);
        window.clearFlags(android.view.WindowManager.LayoutParams.FLAG_TRANSLUCENT_STATUS
                | android.view.WindowManager.LayoutParams.FLAG_TRANSLUCENT_NAVIGATION);
        window.addFlags(android.view.WindowManager.LayoutParams.FLAG_DRAWS_SYSTEM_BAR_BACKGROUNDS);
        window.setStatusBarColor(android.graphics.Color.TRANSPARENT);
        window.setNavigationBarColor(android.graphics.Color.TRANSPARENT);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            window.setStatusBarContrastEnforced(false);
            window.setNavigationBarContrastEnforced(false);
        }
        androidx.core.view.WindowInsetsControllerCompat controller =
                androidx.core.view.WindowCompat.getInsetsController(window, window.getDecorView());
        if (controller != null) {
            controller.setAppearanceLightStatusBars(true);
            controller.setAppearanceLightNavigationBars(true);
        }
        View content = findViewById(android.R.id.content);
        if (content != null) {
            content.setPadding(0, 0, 0, 0);
        }
    }

    private com.limelight.piulink.MatteHomeController.Callbacks createMatteCallbacks() {
        return new com.limelight.piulink.MatteHomeController.Callbacks() {
            @Override
            public ComputerDetails findComputer(String uuid) {
                return findComputerByUuid(uuid);
            }

            @Override
            public ComputerManagerService.ComputerManagerBinder getManagerBinder() {
                return managerBinder;
            }

            @Override
            public void connectDesktop(ComputerDetails pc, boolean invitationOnly) {
                if (pc.pairState != PairState.PAIRED) {
                    if (pc.deviceAccessRequired && pc.state == ComputerDetails.State.ONLINE && pc.activeAddress != null) {
                        if (matteHome != null && matteHome.isPageLoaded()) {
                            startMatteDeviceAccess(pc);
                        } else {
                            openDeviceAccessPairing(pc);
                        }
                    } else {
                        doPair(pc);
                    }
                } else {
                    openSavedDesktop(pc, invitationOnly);
                }
            }

            @Override
            public void cancelConnect() {
                cancelRouteRequest();
            }

            @Override
            public void scanQr(Intent scanIntent) {
                startActivityForResult(scanIntent, REQUEST_MATTE_SCAN_QR);
                com.limelight.piulink.PiuLinkTransitions.applyModalEnter(PcView.this);
            }

            @Override
            public void addManual(String raw) {
                addManual(raw, null);
            }

            @Override
            public void addManual(String raw, String password) {
                addManual(raw, password, false);
            }

            @Override
            public void addManual(String raw, String password, boolean remember) {
                Intent intent = new Intent(PcView.this, AddComputerManually.class)
                        .putExtra(AddComputerManually.EXTRA_AUTO_ADD_HOST, raw);
                if (password != null && !password.trim().isEmpty()) {
                    intent.putExtra(AddComputerManually.EXTRA_AUTO_ADD_PASSWORD, password.trim());
                    intent.putExtra(AddComputerManually.EXTRA_REMEMBER_PASSWORD, remember);
                }
                startActivityForResult(intent, REQUEST_DESKTOP_ROUTE);
                com.limelight.piulink.PiuLinkTransitions.applyForward(PcView.this);
            }

            @Override
            public void refreshDiscovery() {
                startComputerUpdates();
                if (managerBinder != null) managerBinder.clearDismissedMdnsHosts();
                syncMatteComputers();
            }

            @Override
            public void openHistory() {
                openRoutePicker(null);
            }

            @Override
            public void openDeviceRoutes(ComputerDetails pc) {
                openRoutePicker(pc);
            }

            @Override
            public void wakeComputer(ComputerDetails pc) {
                doWakeOnLan(pc);
            }

            @Override
            public void openSsh(ComputerDetails pc) {
                openTerminal(pc);
            }

            @Override
            public void sendFile(ComputerDetails pc) {
                pendingSendFileUuid = pc.uuid;
                Intent picker = new Intent(Intent.ACTION_OPEN_DOCUMENT)
                        .addCategory(Intent.CATEGORY_OPENABLE)
                        .setType("*/*")
                        .putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
                try {
                    startActivityForResult(picker, REQUEST_MATTE_PICK_FILES);
                } catch (android.content.ActivityNotFoundException error) {
                    pendingSendFileUuid = null;
                    Toast.makeText(PcView.this, R.string.transfer_picker_unavailable, Toast.LENGTH_LONG).show();
                }
            }

            @Override
            public void openAssistant(ComputerDetails pc) {
                showConnectionAssistant(pc);
            }

            @Override
            public void quitRunningApp(ComputerDetails pc, int expectedAppId) {
                if (managerBinder == null) {
                    Toast.makeText(PcView.this, R.string.error_manager_not_running, Toast.LENGTH_SHORT).show();
                    return;
                }
                if (expectedAppId <= 0) {
                    return;
                }
                ServerHelper.doQuit(PcView.this, pc, new NvApp("app", expectedAppId, false), managerBinder,
                        () -> runOnUiThread(() -> {
                            if (managerBinder != null) {
                                managerBinder.invalidateStateForComputer(pc.uuid);
                            }
                        }));
            }

            @Override
            public void removeComputer(ComputerDetails pc) {
                if (managerBinder == null) {
                    Toast.makeText(PcView.this, R.string.error_manager_not_running, Toast.LENGTH_LONG).show();
                    return;
                }
                PcView.this.removeComputer(pc);
            }

            @Override
            public void openAppList(ComputerDetails pc, boolean showHidden) {
                doAppList(pc, false, showHidden, false);
            }

            @Override
            public void cancelPairing() {
                pairingCancelled = true;
                cancelMatteDeviceAccess();
                if (matteHome != null) {
                    matteHome.dismissPairing();
                }
            }

            @Override
            public void submitAccessPassword(String password) {
                submitMatteAccessPassword(password, false, false);
            }

            @Override
            public void submitAccessPassword(String password, boolean remember) {
                submitMatteAccessPassword(password, remember, false);
            }

            @Override
            public void requestOwnerApproval() {
                if (pendingAccessPc != null && approvalAuthThread == null) {
                    startMatteOwnerApproval(pendingAccessPc, accessSessionId, confirmedAccessPin);
                }
            }

            private String lastCertRepairUuid;
            private long lastCertRepairAtMs;

            @Override
            public void onClientCertRejected(ComputerDetails pc) {
                if (pc == null || !inForeground || isFinishing() || isDestroyed()) return;
                if (pairingInProgress || openingLibrary || pendingAccessPc != null) return;
                long now = android.os.SystemClock.elapsedRealtime();
                if (pc.uuid != null && pc.uuid.equalsIgnoreCase(lastCertRepairUuid) && (now - lastCertRepairAtMs) < 15_000L) {
                    return;
                }
                lastCertRepairUuid = pc.uuid;
                lastCertRepairAtMs = now;
                com.limelight.utils.CacheHelper.deleteCacheFile(getCacheDir(), "applist", pc.uuid);
                com.limelight.piulink.access.DeviceAccessFlow.clearPermit(pc.uuid);
                Toast.makeText(PcView.this, R.string.pair_cert_rejected_repairing, Toast.LENGTH_LONG).show();
                doPair(pc);
            }

            @Override
            public void onComputersSynced() {
                if (pcGridAdapter != null) pcGridAdapter.notifyDataSetChanged();
                syncMatteComputers();
            }
        };
    }

    private ComputerDetails findComputerByUuid(String uuid) {
        if (uuid == null || uuid.isEmpty()) return null;
        if (pcGridAdapter != null) {
            for (int i = 0; i < pcGridAdapter.getCount(); i++) {
                ComputerDetails details = ((ComputerObject) pcGridAdapter.getItem(i)).details;
                if (uuid.equalsIgnoreCase(details.uuid)) return details;
            }
        }
        return managerBinder != null ? managerBinder.getComputer(uuid) : null;
    }

    private void syncMatteComputers() {
        if (matteHome == null || pcGridAdapter == null) return;
        pcGridAdapter.sortList();
        java.util.ArrayList<ComputerDetails> list = new java.util.ArrayList<>(pcGridAdapter.getCount());
        for (int i = 0; i < pcGridAdapter.getCount(); i++) {
            list.add(((ComputerObject) pcGridAdapter.getItem(i)).details);
        }
        matteHome.syncComputers(list);
    }

    private void startMatteDeviceAccess(ComputerDetails pc) {
        if (managerBinder == null) {
            Toast.makeText(this, R.string.error_manager_not_running, Toast.LENGTH_LONG).show();
            return;
        }
        if (pc.activeAddress == null) {
            showConnectionAssistant(pc);
            return;
        }
        cancelMatteDeviceAccess();
        final int sessionId = ++accessSessionId;
        pendingAccessPc = pc;
        wrongPasswordAttempts = 0;
        confirmedAccessPin = com.limelight.piulink.access.DeviceAccessFlow.pinnedKey(this, pc.uuid);
        if (confirmedAccessPin != null && matteHome != null && matteHome.isPageLoaded()) {
            showMatteApprovalModal(pc, confirmedAccessPin, "", false, false);
        } else if (matteHome != null) {
            matteHome.setConnectingState(true, getString(R.string.pairing), pc.uuid);
        }
        startMatteOwnerApproval(pc, sessionId, confirmedAccessPin);
        if (confirmedAccessPin != null) {
            String rememberedPwd = com.limelight.piulink.access.RememberedPasswordStore.load(this, pc.uuid);
            if (rememberedPwd != null && !rememberedPwd.isEmpty()) {
                submitMatteAccessPassword(rememberedPwd, true, true);
            }
        }
    }

    private void showMatteApprovalModal(ComputerDetails pc, String pin, String error,
                                        boolean passwordBusy, boolean clearPassword) {
        if (matteHome == null || !matteHome.isPageLoaded() || pc == null) return;
        String displayName = com.limelight.piulink.DeviceRemarks.displayName(this, pc);
        String shortFp = com.limelight.piulink.access.DeviceAccessFlow.shortFingerprint(pin);
        matteHome.showAccessPrompt(displayName, shortFp, error, pc.uuid, true, passwordBusy, clearPassword);
    }

    private void startMatteOwnerApproval(ComputerDetails pc, int sessionId, String pin) {
        if (managerBinder == null || pc == null || pc.activeAddress == null) return;
        cancelMatteApprovalWaitOnly();
        final ComputerManagerService.ComputerManagerBinder binder = managerBinder;
        final android.os.CancellationSignal cancellation = new android.os.CancellationSignal();
        approvalAuthCancellation = cancellation;
        Thread thread = new Thread(() -> {
            Thread current = Thread.currentThread();
            try {
                String connectedId = binder.addDirect(pc.activeAddress, pc.uuid, pin, null, true, cancellation);
                runOnUiThread(() -> {
                    if (sessionId != accessSessionId || approvalAuthThread != current || isFinishing() || isDestroyed()) return;
                    completeMatteDeviceAccessSuccess(pc, connectedId);
                });
            } catch (com.limelight.piulink.access.DeviceAccessFlow.ConfirmHost first) {
                runOnUiThread(() -> {
                    if (sessionId != accessSessionId || approvalAuthThread != current || isFinishing() || isDestroyed()) return;
                    approvalAuthThread = null;
                    approvalAuthCancellation = null;
                    if (matteHome != null) matteHome.setConnectingState(false, "", "");
                    new TouchDialog(PcView.this)
                            .setTitle(R.string.device_host_identity)
                            .setMessage(getString(R.string.device_verify_host,
                                    com.limelight.piulink.access.DeviceAccessFlow.shortFingerprint(first.fingerprint)))
                            .setNegativeButton(android.R.string.cancel, (d, w) -> {
                                if (sessionId != accessSessionId) return;
                                cancelMatteDeviceAccess();
                                if (matteHome != null) matteHome.dismissPairing();
                            })
                            .setOnCancelListener(d -> {
                                if (sessionId != accessSessionId) return;
                                cancelMatteDeviceAccess();
                                if (matteHome != null) matteHome.dismissPairing();
                            })
                            .setPositiveButton(R.string.device_match, (d, w) -> {
                                if (sessionId != accessSessionId || isFinishing() || isDestroyed()) return;
                                confirmedAccessPin = first.fingerprint;
                                showMatteApprovalModal(pc, confirmedAccessPin, "", false, false);
                                startMatteOwnerApproval(pc, sessionId, confirmedAccessPin);
                                String rememberedPwd = com.limelight.piulink.access.RememberedPasswordStore.load(PcView.this, pc.uuid);
                                if (rememberedPwd != null && !rememberedPwd.isEmpty()) {
                                    submitMatteAccessPassword(rememberedPwd, true, true);
                                }
                            })
                            .show();
                });
            } catch (com.limelight.piulink.access.DeviceAccessFlow.CompanionUnreachableException companionErr) {
                runOnUiThread(() -> {
                    if (sessionId != accessSessionId || approvalAuthThread != current || isFinishing() || isDestroyed()) return;
                    approvalAuthThread = null;
                    approvalAuthCancellation = null;
                    if (matteHome != null) matteHome.setConnectingState(false, "", "");
                    if (!cancellation.isCanceled()) {
                        abortMatteDeviceAccess(getString(R.string.device_companion_port_unreachable, companionErr.port));
                    }
                });
            } catch (com.limelight.piulink.access.DeviceAccessFlow.AuthRequired auth) {
                runOnUiThread(() -> {
                    if (sessionId != accessSessionId || approvalAuthThread != current || isFinishing() || isDestroyed()) return;
                    approvalAuthThread = null;
                    approvalAuthCancellation = null;
                    if (matteHome != null) matteHome.setConnectingState(false, "", "");
                    if ("ApprovalDenied".equals(auth.status)) {
                        abortMatteDeviceAccess(getString(R.string.device_owner_declined));
                    } else if ("Declined".equals(auth.status)) {
                        showMatteApprovalModal(pc, confirmedAccessPin, getString(R.string.device_owner_declined), passwordAuthThread != null, false);
                    } else if ("ApprovalTimedOut".equals(auth.status) || "ApprovalInterrupted".equals(auth.status)) {
                        // Keep the unified modal open so the user can still enter the password.
                        showMatteApprovalModal(pc, confirmedAccessPin, "", passwordAuthThread != null, false);
                    } else {
                        abortMatteDeviceAccess(getString(matteAccessMessage(auth.status)));
                    }
                });
            } catch (InterruptedException ignored) {
                Thread.currentThread().interrupt();
            } catch (IOException | RuntimeException error) {
                runOnUiThread(() -> {
                    if (sessionId != accessSessionId || approvalAuthThread != current || isFinishing() || isDestroyed()) return;
                    approvalAuthThread = null;
                    approvalAuthCancellation = null;
                    if (matteHome != null) matteHome.setConnectingState(false, "", "");
                    if (!cancellation.isCanceled()) {
                        abortMatteDeviceAccess(getString(R.string.direct_host_unavailable));
                    }
                });
            }
        }, "PiuLink Matte approval");
        approvalAuthThread = thread;
        thread.start();
    }

    private void submitMatteAccessPassword(String password, boolean remember, boolean fromRememberedStore) {
        final ComputerDetails pc = pendingAccessPc;
        final ComputerManagerService.ComputerManagerBinder binder = managerBinder;
        if (pc == null || pc.activeAddress == null || binder == null || password == null || password.isEmpty()) return;
        // Keep approvalAuthThread running in parallel while verifying the password!
        cancelMattePasswordAttemptOnly();
        final int sessionId = accessSessionId;
        final String pin = confirmedAccessPin;
        final android.os.CancellationSignal cancellation = new android.os.CancellationSignal();
        passwordAuthCancellation = cancellation;
        showMatteApprovalModal(pc, pin, "", true, false);
        Thread thread = new Thread(() -> {
            Thread current = Thread.currentThread();
            try {
                String connectedId = binder.addDirect(pc.activeAddress, pc.uuid, pin, password, false, cancellation);
                runOnUiThread(() -> {
                    if (sessionId != accessSessionId || passwordAuthThread != current || isFinishing() || isDestroyed()) return;
                    if (!fromRememberedStore) {
                        String targetUuid = (connectedId != null && !connectedId.isEmpty()) ? connectedId : pc.uuid;
                        if (remember) {
                            com.limelight.piulink.access.RememberedPasswordStore.save(this, targetUuid, password);
                            if (pc.uuid != null && !pc.uuid.equalsIgnoreCase(targetUuid)) {
                                com.limelight.piulink.access.RememberedPasswordStore.save(this, pc.uuid, password);
                            }
                        } else {
                            com.limelight.piulink.access.RememberedPasswordStore.clear(this, targetUuid);
                            com.limelight.piulink.access.RememberedPasswordStore.clear(this, pc.uuid);
                        }
                    }
                    completeMatteDeviceAccessSuccess(pc, connectedId);
                });
            } catch (com.limelight.piulink.access.DeviceAccessFlow.AuthRequired auth) {
                runOnUiThread(() -> {
                    if (sessionId != accessSessionId || passwordAuthThread != current || isFinishing() || isDestroyed()) return;
                    passwordAuthThread = null;
                    passwordAuthCancellation = null;
                    if ("PasswordRejected".equals(auth.status)) {
                        com.limelight.piulink.access.RememberedPasswordStore.clear(this, pc.uuid);
                        if (fromRememberedStore) {
                            showMatteApprovalModal(pc, pin, getString(R.string.device_remembered_password_expired), false, true);
                            return;
                        }
                        wrongPasswordAttempts++;
                        if (wrongPasswordAttempts >= com.limelight.piulink.access.DeviceAccessFlow.MAX_PASSWORD_ATTEMPTS) {
                            abortMatteDeviceAccess(getString(R.string.device_approval_password_exhausted));
                        } else {
                            int remaining = com.limelight.piulink.access.DeviceAccessFlow.MAX_PASSWORD_ATTEMPTS - wrongPasswordAttempts;
                            showMatteApprovalModal(pc, pin,
                                    getString(R.string.device_approval_password_retry, remaining),
                                    false, true);
                        }
                    } else if (com.limelight.piulink.access.DeviceAccessFlow.isDeclined(auth.status)) {
                        abortMatteDeviceAccess(getString(R.string.device_owner_declined));
                    } else {
                        abortMatteDeviceAccess(getString(matteAccessMessage(auth.status)));
                    }
                });
            } catch (com.limelight.piulink.access.DeviceAccessFlow.CompanionUnreachableException companionErr) {
                runOnUiThread(() -> {
                    if (sessionId != accessSessionId || passwordAuthThread != current || isFinishing() || isDestroyed()) return;
                    passwordAuthThread = null;
                    passwordAuthCancellation = null;
                    if (!cancellation.isCanceled()) {
                        showMatteApprovalModal(pc, pin,
                                getString(R.string.device_companion_port_unreachable, companionErr.port),
                                false, false);
                    }
                });
            } catch (InterruptedException ignored) {
                Thread.currentThread().interrupt();
            } catch (IOException | RuntimeException error) {
                runOnUiThread(() -> {
                    if (sessionId != accessSessionId || passwordAuthThread != current || isFinishing() || isDestroyed()) return;
                    passwordAuthThread = null;
                    passwordAuthCancellation = null;
                    if (!cancellation.isCanceled()) {
                        showMatteApprovalModal(pc, pin, getString(R.string.direct_host_unavailable), false, false);
                    }
                });
            }
        }, "PiuLink Matte password");
        passwordAuthThread = thread;
        thread.start();
    }

    private void completeMatteDeviceAccessSuccess(ComputerDetails pc, String connectedId) {
        cancelMatteDeviceAccess();
        if (matteHome != null) {
            matteHome.dismissPairing();
        }
        if (connectedId != null) {
            ComputerDetails peer = managerBinder != null ? managerBinder.getComputer(connectedId) : pc;
            if (peer != null && peer.serverCert != null) {
                doAppList(peer, true, false, true);
            } else {
                startComputerUpdates();
            }
        } else {
            if (matteHome != null) matteHome.showToast(getString(R.string.addpc_fail));
            startComputerUpdates();
        }
    }

    private void abortMatteDeviceAccess(String toastMessage) {
        cancelMatteDeviceAccess();
        if (matteHome != null) {
            matteHome.dismissPairing();
            if (toastMessage != null && !toastMessage.isEmpty()) {
                matteHome.showToast(toastMessage);
            }
        } else if (toastMessage != null && !toastMessage.isEmpty()) {
            Toast.makeText(this, toastMessage, Toast.LENGTH_LONG).show();
        }
        startComputerUpdates();
    }

    private void cancelMatteApprovalWaitOnly() {
        if (approvalAuthThread != null) {
            approvalAuthThread.interrupt();
            approvalAuthThread = null;
        }
        if (approvalAuthCancellation != null) {
            approvalAuthCancellation.cancel();
            approvalAuthCancellation = null;
        }
    }

    private void cancelMattePasswordAttemptOnly() {
        if (passwordAuthThread != null) {
            passwordAuthThread.interrupt();
            passwordAuthThread = null;
        }
        if (passwordAuthCancellation != null) {
            passwordAuthCancellation.cancel();
            passwordAuthCancellation = null;
        }
    }

    private void cancelMatteDeviceAccess() {
        accessSessionId++;
        cancelMatteApprovalWaitOnly();
        cancelMattePasswordAttemptOnly();
        pendingAccessPc = null;
        confirmedAccessPin = null;
        wrongPasswordAttempts = 0;
        if (matteHome != null) {
            matteHome.setConnectingState(false, "", "");
        }
    }

    private static int matteAccessMessage(String status) {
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

    public static class ComputerObject {
        public ComputerDetails details;

        public ComputerObject(ComputerDetails details) {
            if (details == null) {
                throw new IllegalArgumentException("details must not be null");
            }
            this.details = details;
        }

        @Override
        public String toString() {
            return details.name;
        }
    }
}
