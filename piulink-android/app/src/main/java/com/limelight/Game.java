package com.limelight;

import androidx.core.content.ContextCompat;


import com.limelight.utils.TouchDialog;

import com.limelight.binding.PlatformBinding;
import com.limelight.binding.audio.AndroidAudioRenderer;
import com.limelight.binding.input.ControllerHandler;
import com.limelight.binding.input.GyroMouseController;
import com.limelight.binding.input.KeyboardTranslator;
import com.limelight.binding.input.capture.InputCaptureManager;
import com.limelight.binding.input.capture.InputCaptureProvider;
import com.limelight.binding.input.touch.AbsoluteTouchContext;
import com.limelight.binding.input.touch.RelativeTouchContext;
import com.limelight.binding.input.driver.UsbDriverService;
import com.limelight.binding.input.evdev.EvdevListener;
import com.limelight.binding.input.touch.TouchContext;
import com.limelight.binding.input.virtual_controller.VirtualController;
import com.limelight.binding.input.virtual_controller.VirtualControllerConfigurationLoader;
import com.limelight.binding.input.virtual_controller.VirtualControllerLayoutSnapshot;
import com.limelight.binding.video.CrashListener;
import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.binding.video.MediaCodecHelper;
import com.limelight.binding.video.PerfOverlayListener;
import com.limelight.binding.video.PerformanceOverlayData;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.NvConnectionListener;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.nvstream.input.KeyboardPacket;
import com.limelight.nvstream.input.MouseButtonPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.GlPreferences;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.piulink.AutoBitrateManager;
import com.limelight.piulink.AutoCodecPolicy;
import com.limelight.piulink.MonitorSelection;
import com.limelight.piulink.StreamViewport;
import com.limelight.piulink.StreamLayout;
import com.limelight.piulink.P2pReconnectPolicy;
import com.limelight.piulink.VirtualControlPresetStore;
import com.limelight.piulink.VirtualControlsPresetManager;
import com.limelight.piulink.virtualkeys.VirtualKeyLayoutStore;
import com.limelight.computers.DirectInviteTunnel;
import com.limelight.piulink.ShortcutRailConfiguration;
import com.limelight.piulink.ShortcutChord;
import com.limelight.ui.GameGestures;
import com.limelight.ui.StreamView;
import com.limelight.ui.PerformanceOverlayView;
import com.limelight.utils.Dialog;
import com.limelight.utils.NetHelper;
import com.limelight.utils.ServerHelper;
import com.limelight.utils.ShortcutHelper;
import com.limelight.utils.SpinnerDialog;
import com.limelight.utils.UiHelper;

import android.annotation.SuppressLint;
import android.annotation.TargetApi;
import android.app.Activity;
import com.limelight.utils.ThemedActivity;
import android.app.AlertDialog;
import android.app.PictureInPictureParams;
import android.app.Service;
import android.content.BroadcastReceiver;
import android.content.ComponentName;
import android.content.Context;
import com.limelight.piulink.RemoteMicrophone;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.ServiceConnection;
import android.content.SharedPreferences;
import android.content.pm.ActivityInfo;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.graphics.Point;
import android.graphics.Rect;
import android.hardware.input.InputManager;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.net.ConnectivityManager;
import android.net.Uri;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.SystemClock;
import android.text.InputFilter;
import android.util.Rational;
import android.view.Display;
import android.view.FocusFinder;
import android.view.InputDevice;
import android.view.HapticFeedbackConstants;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.Surface;
import android.view.SurfaceHolder;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.ViewGroup;
import android.view.View.OnGenericMotionListener;
import android.view.View.OnSystemUiVisibilityChangeListener;
import android.view.View.OnTouchListener;
import android.view.ViewTreeObserver;
import android.view.Window;
import android.view.WindowManager;
import android.view.animation.DecelerateInterpolator;
import android.widget.FrameLayout;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;
import android.widget.GridLayout;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;

import org.json.JSONException;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.net.InetAddress;
import java.nio.charset.StandardCharsets;
import java.security.cert.CertificateException;
import java.security.cert.CertificateFactory;
import java.security.cert.X509Certificate;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;


public class Game extends ThemedActivity implements SurfaceHolder.Callback,
        OnGenericMotionListener, OnTouchListener, NvConnectionListener, EvdevListener,
        OnSystemUiVisibilityChangeListener, GameGestures, StreamView.InputCallbacks,
        PerfOverlayListener, UsbDriverService.UsbDriverStateListener, View.OnKeyListener {
    private int lastButtonState = 0;

    // Only 2 touches are supported
    private final TouchContext[] touchContextMap = new TouchContext[2];

    private static final int REFERENCE_HORIZ_RES = 1280;
    private static final int REFERENCE_VERT_RES = 720;

    private static final int STYLUS_DOWN_DEAD_ZONE_DELAY = 100;
    private static final int STYLUS_DOWN_DEAD_ZONE_RADIUS = 20;

    private static final int STYLUS_UP_DEAD_ZONE_DELAY = 150;
    private static final int STYLUS_UP_DEAD_ZONE_RADIUS = 50;

    private ControllerHandler controllerHandler;
    KeyboardTranslator keyboardTranslator;
    com.limelight.piulink.KeyboardCustomization keySettings;
    private final com.limelight.piulink.HeldRemoteKeys keyOwners = new com.limelight.piulink.HeldRemoteKeys();
    static final int BOTTOM_KEYS = Integer.MIN_VALUE, RAIL_KEYS = Integer.MIN_VALUE + 1;
    private static final int VIRTUAL_KEYS = Integer.MIN_VALUE + 2;
    private final GameReconnectController reconnectController = new GameReconnectController(this);
    private final GameLocalCursorController localCursorController = new GameLocalCursorController(this);
    private final GameShortcutRailController shortcutRailController = new GameShortcutRailController(this);
    private final GameHudController hudController = new GameHudController(this);
    private VirtualController virtualController;
    private boolean keyboardInterceptorWarningShown;
    private static final String PREF_ALT_SWITCH_ACCESSIBILITY_HINT_SHOWN = "alt_switch_accessibility_hint_shown";
    private static final long ALT_SWITCH_WINDOW_MS = 2500L;
    private long lastAltShortcutUptimeMs = 0L;
    private boolean pendingAltSwitchAccessibilityHint = false;

    PreferenceConfiguration prefConfig;
    int initialPrefWidth;
    int initialPrefHeight;
    int initialPrefFps;
    private SharedPreferences tombstonePrefs;

    NvConnection conn;
    private Runnable pendingReconnectQuit;
    private AlertDialog reconnectQuitDialog;
    private SpinnerDialog spinner;
    private boolean displayedFailureDialog = false;
    private boolean connecting = false;
    boolean connected = false;
    private long connectionStartedAt;
    private boolean firstVideoFrameRendered;
    private long stageStartedAt;
    private boolean autoEnterPip = false;
    boolean streamPageStopped;
    private boolean backgroundTransitionRequested;
    private String backgroundSession;
    private boolean pipExited;
    private boolean backgroundStopped;
    private final com.limelight.piulink.BackgroundBitrateState backgroundBitrate =
            new com.limelight.piulink.BackgroundBitrateState(750);

    // Some launchers send onStop before the mode-change callback when dismissing PiP.
    // An expansion instead resumes the activity and releases the old service session.
    private void checkPipDismissed() {
        String session = backgroundSession;
        if (session == null || !backgroundStopped) return;
        reconnectHandler.postDelayed(() -> {
            if (session.equals(backgroundSession) && backgroundStopped && !activityResumed &&
                    !inPictureInPicture() && !isFinishing() && !isDestroyed() &&
                    !suppressDisconnectOnTransientActivity) {
                disconnectFromStreamMenu();
            }
        }, 500);
    }
    private int displaySwitchGeneration;
    private boolean activityResumed;
    final com.limelight.binding.input.MouseInputStats mouseInputStats =
            new com.limelight.binding.input.MouseInputStats();
    final com.limelight.binding.input.MouseInputStats touchInputStats =
            new com.limelight.binding.input.MouseInputStats();
    private boolean surfaceCreated = false;
    private boolean attemptedConnection = false;
    private int suppressPipRefCount = 0;
    private String pcName;
    private String appName;
    private NvApp app;
    private float desiredRefreshRate;

    InputCaptureProvider inputCaptureProvider;
    private final com.limelight.binding.input.RelativeMouseMotion relativeMouseMotion =
            new com.limelight.binding.input.RelativeMouseMotion();
    private final com.limelight.binding.input.ExternalTrackpadScrollHelper externalTrackpadScroll =
            new com.limelight.binding.input.ExternalTrackpadScrollHelper();
    private int modifierFlags = 0;
    private boolean grabbedInput = true;
    boolean cursorVisible = false;
    boolean touchCursorAck, touchCursorActive, touchPointerKnown;
    private float touchPointerX = .5f, touchPointerY = .5f;
    private static final int SHAPE_SCROLL = 14;
    private static final int SHAPE_SCROLL_UP = 15;
    private static final int SHAPE_SCROLL_DOWN = 16;
    private int hostCursorShape = 0;
    private int touchCursorShape = -1;
    private boolean scrollCursorActive;
    private float scrollAnchorX = Float.NaN;
    private float scrollAnchorY = Float.NaN;
    private android.widget.ImageView touchCursor;
    final Handler cursorHandler = new Handler(Looper.getMainLooper());
    int cursorUpdateGeneration;
    private boolean waitingForAllModifiersUp = false;
    private int specialKeyCode = KeyEvent.KEYCODE_UNKNOWN;
    StreamView streamView;
    private long lastAbsTouchUpTime = 0;
    private long lastAbsTouchDownTime = 0;
    private float lastAbsTouchUpX, lastAbsTouchUpY;
    private float lastAbsTouchDownX, lastAbsTouchDownY;
    private boolean ignoringLetterboxGesture;
    private final StreamViewport viewport = new StreamViewport();
    private long lastLocalViewportMotion;
    private float captureFractionX = 1f, captureFractionY = 1f;
    private int lastCaptureWidth, lastCaptureHeight;
    private long panFrameTime;
    private float panResponseMs;
    private final Runnable panFrame = new Runnable() {
        @Override public void run() {
            if (panFrameTime == 0 || streamView == null) return;
            long now = System.nanoTime();
            float elapsedMs = (now - panFrameTime) / 1_000_000f;
            float x = StreamViewport.approach(streamView.getTranslationX(), viewport.x, elapsedMs, panResponseMs);
            float y = StreamViewport.approach(streamView.getTranslationY(), viewport.y, elapsedMs, panResponseMs);
            streamView.setTranslationX(x);
            streamView.setTranslationY(y);
            drawTouchPointer();
            if (x == viewport.x && y == viewport.y) panFrameTime = 0;
            else {
                panFrameTime = now;
                streamView.postOnAnimation(this);
            }
        }
    };
    private boolean pinching, pendingPinch;
    private float pinchSpan, pinchMidX, pinchMidY;
    private boolean softwareKeyboardVisible;
    private com.limelight.piulink.SessionInputHints inputHints;
    private boolean hostUsingMicrophone, demandMuted, demandCapture;
    private Boolean hostMicrophoneSupported;
    private boolean microphoneStatusChecked;
    private long mousePressedAt;
    private float mousePressedX, mousePressedY;
    private static final int REQUEST_POST_NOTIFICATIONS = 48012;
    private static final int REQUEST_REMOTE_MIC = 48013;
    private static final String PREF_STREAM_NOTIFICATION_PROMPTED = "piulink_stream_notif_prompted";
    X509Certificate serverCert;
    private RemoteMicrophone remoteMic;
    private TextView micButton, micBadge, micDetail;
    private String micDevice, micMessage;
    private String fallbackMicSessionId;
    private boolean micPermissionPending, micPermissionGranted;
    private boolean notificationPermissionPending;
    private boolean inStreamSettingsOpen;
    private boolean tvBackLongPressConsumed;
    private AudioManager audioManager;
    private AudioFocusRequest audioFocusRequest;
    private boolean hasAudioFocus;
    private boolean noisyReceiverRegistered;
    private final AudioManager.OnAudioFocusChangeListener audioFocusChangeListener = focusChange -> {
        if (focusChange == AudioManager.AUDIOFOCUS_LOSS
                || focusChange == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT) {
            LimeLog.info("Audio focus lost: " + focusChange);
        } else if (focusChange == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK) {
            LimeLog.info("Audio focus duck requested");
        } else if (focusChange == AudioManager.AUDIOFOCUS_GAIN) {
            LimeLog.info("Audio focus regained");
        }
    };
    private final BroadcastReceiver becomingNoisyReceiver = new BroadcastReceiver() {
        @Override
        public void onReceive(Context context, Intent intent) {
            if (AudioManager.ACTION_AUDIO_BECOMING_NOISY.equals(intent.getAction())) {
                LimeLog.info("Audio becoming noisy (headphones unplugged or BT disconnected); muting stream audio");
                AndroidAudioRenderer.setNoisyMuted(true);
                runOnUiThread(() -> {
                    if (!isFinishing() && !isDestroyed()) {
                        Toast.makeText(Game.this, R.string.audio_noisy_muted_toast, Toast.LENGTH_LONG).show();
                    }
                });
            }
        }
    };
    private View keyboardLayoutRoot;
    private ViewTreeObserver.OnGlobalLayoutListener keyboardLayoutListener;

    boolean isHidingOverlays;
    private TextView notificationOverlayView;
    private int requestedNotificationOverlayVisibility = View.GONE;
    private int lastConnectionStatus = MoonBridge.CONN_STATUS_OKAY;
    private TextView touchModeMenuButton, touchpadSpeedMenuButton;
PerformanceOverlayView performanceOverlayView;
    static final int HUD_MODE_OFF = 0;
    static final int HUD_MODE_SIMPLE = 1;
    static final int HUD_MODE_DETAILED = 2;
    int hudMode = HUD_MODE_OFF;
    private TextView gestureHintView;
    private final Handler gestureHintHandler = new Handler(Looper.getMainLooper());
    private final Runnable gestureHintHideRunnable = this::hideGestureHint;
    private final Runnable gestureLongPressRunnable = this::onGestureLongPress;
    private static final int GESTURE_HINT_NONE = 0;
    private static final int GESTURE_HINT_DRAG = 1;
    private static final int GESTURE_HINT_SCROLL = 2;
    private static final int TRACKPAD_DRAG_HINT_DELAY_MS = 650;
    private static final int DIRECT_LONG_PRESS_HINT_DELAY_MS = 520;
    private int gestureHintMode = GESTURE_HINT_NONE;
    private boolean gestureFingerDown;
    private boolean gestureLongPressTriggered;
    private boolean gestureMultiTouchActive;
    private float gestureDownX, gestureDownY;
    private boolean twoFingerScrollTracking;
    private boolean twoFingerScrollShown;
    private float twoFingerStartX, twoFingerStartY, twoFingerStartSpan;
    ScrollView shortcutRail;
    GridLayout shortcutRailItems;
    View shortcutRailHandle;
    View shortcutRailTrigger;
    View streamMenuHandle;
    View streamOverlayScrim;
    LinearLayout streamMenuPanel;
    private int streamMenuWindowWidth;
    private int streamMenuBaseLeftPx;
    private int streamMenuDrawerWidthPx;
    private android.widget.SeekBar streamUiOffsetSlider;
    private TextView streamUiOffsetValue;
    private View.OnLayoutChangeListener overlayDecorLayoutListener;
    private int lastResponsiveOverlayWidth;
    private int lastResponsiveOverlayHeight;
    private int lastResponsiveOverlaySmallestWidthDp;
    enum StreamMenuTab {
        SCREEN(R.string.stream_tab_screen, R.id.streamMenuScreenPage),
        INPUT(R.string.stream_tab_input, R.id.streamMenuInputPage),
        SESSION(R.string.stream_tab_session, R.id.streamMenuSessionPage),
        CONNECTION(R.string.stream_tab_connection, R.id.streamMenuConnectionPage);

        final int label;
        final int page;

        StreamMenuTab(int label, int page) {
            this.label = label;
            this.page = page;
        }
    }

    final TextView[] streamTabButtons = new TextView[StreamMenuTab.values().length];
    StreamMenuTab selectedStreamTab = StreamMenuTab.SCREEN;
    private ScrollView streamMenuScroll;
    private View streamMenuHeaderRow;
    private View streamMenuCompactBar;
    private View streamMenuFooter;
    View streamMenuClose;
    private View streamMenuCompactClose;
    private View streamMenuCompactSettings;
    private View streamMenuCompactExit;
    private TextView zoomUnlockPill;
    private TextView gameLookExitPill;
    View streamMenuExit;
    private TextView streamToastPill;
    private TextView streamQuickPerfTile;
    private TextView streamQuickTouchTile;
    private LinearLayout streamInputColumnsContainer;
    private LinearLayout streamInputLeftCol;
    private LinearLayout streamInputRightCol;
    private TextView touchModeTrackpadPill;
    private TextView touchModeDirectPill;
    private LinearLayout streamPointerBentoCard;
    private LinearLayout streamInputShortcutsCard;
    private final Runnable hideStreamToastRunnable = this::hideStreamToast;
    private LinearLayout streamDisplayContent;
    private MonitorSelection.StreamDisplayAttachment streamDisplayAttachment;
    private TextView localCursorMenuButton;
    private GameStreamBentoUiHelper.BentoToggleChip leftFloatingBallChip;
    private TextView hostScreenOffMenuButton;
    private boolean hostScreenOffEnabled;
    private int hostScreenOffPollGen;
    private static final String PREF_HOST_SCREEN_OFF = "piulink_host_screen_off";
    private TextView lockOnDisconnectMenuButton;
    private boolean lockOnDisconnectEnabled;
    private int lockOnDisconnectPollGen;
    private static final String PREF_LOCK_ON_DISCONNECT = "piulink_lock_on_disconnect";
    private static final String PREF_VIRTUAL_CONTROLS_MODE = "piulink_virtual_controls_mode";
    private static final String VIRTUAL_CONTROLS_MODE_GAMEPAD = "gamepad";
    private static final String VIRTUAL_CONTROLS_MODE_KEYS = "keys";
    private LinearLayout virtualControlsCard;
    private android.widget.Switch virtualControlsSwitch;
    private LinearLayout virtualControlsModeRow;
    private TextView virtualControlsGamepadPill;
    private TextView virtualControlsKeysPill;
    private TextView virtualKeysMenuButton;
    private TextView virtualKeysEditMenuButton;
    private TextView virtualGamepadMenuButton;
    private TextView virtualGamepadEditMenuButton;
    private TextView virtualGamepadResetMenuButton;
    private String virtualControlsMode = VIRTUAL_CONTROLS_MODE_GAMEPAD;
    private boolean updatingVirtualControlSwitches;
    private boolean suppressDisconnectOnTransientActivity;
    private static final String STATE_SUPPRESS_DISCONNECT_ON_TRANSIENT_ACTIVITY = "piulink.suppressDisconnectOnTransientActivity";
    private static final String STATE_IN_STREAM_SETTINGS_OPEN = "piulink.inStreamSettingsOpen";
    private static final String STATE_PENDING_PRESET_IMPORT_KIND = "piulink.pendingPresetImportKind";
    private static final String STATE_PENDING_PRESET_EXPORT_KIND = "piulink.pendingPresetExportKind";
    private static final String STATE_PENDING_PRESET_EXPORT_NAME = "piulink.pendingPresetExportName";
    private static final String STATE_PENDING_PRESET_EXPORT_PRESET_ID = "piulink.pendingPresetExportPresetId";
    private final java.util.concurrent.atomic.AtomicInteger virtualPresetIoGeneration =
            new java.util.concurrent.atomic.AtomicInteger(0);
    private VirtualControlPresetStore.Kind pendingPresetImportKind;
    private VirtualControlPresetStore.Kind pendingPresetExportKind;
    private String pendingPresetExportPresetId;
    private String pendingPresetExportName;
    private String pendingPresetExportJson;
    private VirtualControlsPresetManager virtualControlsPresetManager;
    private TextView gameLookMenuButton;
    com.limelight.piulink.virtualkeys.VirtualKeyOverlayController virtualKeyOverlay;
    boolean gameLookMode;
    boolean zoomLocked;
    private int gameLookPointerId = MotionEvent.INVALID_POINTER_ID;
    private float gameLookLastX;
    private float gameLookLastY;
    private float gameLookAccumX;
    private float gameLookAccumY;
    private static final float GAME_LOOK_SENSITIVITY = 1.6f;
    private TextView performanceMenuButton;
    private com.limelight.piulink.StreamHudSegmentedPicker hudSegmentedPicker;
    private GameStreamBentoUiHelper.BentoFeatureTile hostScreenOffTile;
    private GameStreamBentoUiHelper.BentoFeatureTile lockOnDisconnectTile;
    private GameStreamBentoUiHelper.BentoFeatureTile localCursorTile;
    private GameStreamBentoUiHelper.BentoFeatureTile gameLookTile;
    private GameStreamBentoUiHelper.BentoFeatureTile gyroMouseTile;
    private GyroMouseController gyroMouseController;
    private GameStreamBentoUiHelper.BentoFeatureTile pipTile;
    private final TextView[] codecPills = new TextView[4];
    private TextView codecTagView;
    private TextView pipMenuButton;
    private TextView backgroundDurationMenuButton;
    boolean streamMenuOpen;
    private boolean consumeOverlayGesture;
    boolean shortcutRailOpen;
    private long suppressOverlayFallbackUntilMs;
    boolean television;
    private final TvStreamKeys tvKeys = new TvStreamKeys();
    AlertDialog tvReconnectDialog;
    private final java.util.Set<Integer> activeGamepadDeviceIds = new java.util.HashSet<>();
    private final InputManager.InputDeviceListener gamepadDeviceCleanupListener =
            new InputManager.InputDeviceListener() {
                @Override
                public void onInputDeviceAdded(int deviceId) {}

                @Override
                public void onInputDeviceRemoved(int deviceId) {
                    activeGamepadDeviceIds.remove(deviceId);
                    neutralizedGamepadDeviceIds.remove(deviceId);
                    if (shortcutRailController != null) {
                        shortcutRailController.removeOverlayHatStateForDevice(deviceId);
                    }
                }

                @Override
                public void onInputDeviceChanged(int deviceId) {}
            };
    private final java.util.Set<Integer> neutralizedGamepadDeviceIds = new java.util.HashSet<>();
    String activeShortcutRailAction;
    int activeShortcutRailKeyCode = KeyEvent.KEYCODE_UNKNOWN;
    byte activeShortcutRailModifiers;

    private MediaCodecDecoderRenderer decoderRenderer;
    private boolean reportedCrash;

    private final Handler autoBitrateHandler = new Handler(Looper.getMainLooper());
    final Handler reconnectHandler = new Handler(Looper.getMainLooper());
    DirectInviteTunnel.Recovery inviteRecovery;
    Thread inviteRecoveryWorker;
    static final String EXTRA_P2P_RECONNECT_ATTEMPT = "PiuLinkP2pReconnectAttempt";
    private static final long P2P_RECONNECT_DELAY_MS = 1200;
    private static final long P2P_RECONNECT_RESET_MS = 30_000;
    private static final long CONTENT_ADAPTIVE_RETRY_MS = 750;
    private static final int CONTENT_ADAPTIVE_MAX_ATTEMPTS = 8;
    private AutoBitrateManager.Session autoBitrateSession;
    String inviteRouteStatus = "";
    private int connectionRouteLabel = R.string.route_address;
    private int lastRequestedNetworkBitrate;
    private int manualStreamBitrateKbps;
    private boolean streamBitrateChangePending;
    private TextView streamBitrateButton;
    private final Runnable restoreInviteBitrate = this::restoreNetworkTargetAfterModeChange;

    private void restoreNetworkTargetAfterModeChange() {
        if (connected && !streamPageStopped && conn != null && lastRequestedNetworkBitrate > 0 &&
                !streamBitrateChangePending && manualStreamBitrateKbps == 0 && conn.setLiveBitrate(lastRequestedNetworkBitrate))
            LimeLog.info("Restored P2P network bitrate after mode change: " + lastRequestedNetworkBitrate + " Kbps");
    }

    private void scheduleInviteBitrateRestore() {
        if (autoBitrateSession == null || !autoBitrateSession.isVpnInvite() || lastRequestedNetworkBitrate <= 0) return;
        // A resolution change can arrive through both Host confirmation and first rendered frame.
        autoBitrateHandler.removeCallbacks(restoreInviteBitrate);
        autoBitrateHandler.postDelayed(restoreInviteBitrate, 250);
    }

    private void updateAutoBitrateForVideoMode(int width, int height, int fps) {
        if (autoBitrateSession == null || width <= 0 || height <= 0 || fps <= 0) return;
        int target = autoBitrateSession.reconfigureVideoMode(width, height, fps);
        if (conn == null || !connected || !conn.supportsPiuLinkControl() ||
                manualStreamBitrateKbps > 0 || streamBitrateChangePending) return;
        if (target > 0 && conn.setLiveBitrate(target)) {
            lastRequestedNetworkBitrate = target;
            LimeLog.info("Auto bitrate updated for video mode " + width + "x" + height + "@" + fps +
                    ": target " + target + " Kbps (ceiling " + autoBitrateSession.getCeilingKbps() + " Kbps)");
        }
    }
    private long streamConnectedAtMs;
    private boolean videoStallReported;
    private final VideoReceiveWindow videoReceiveWindow = new VideoReceiveWindow();
    private final long[] videoFrameCounts = new long[2];
    private int contentAdaptiveAttempts;
    private boolean contentAdaptiveControlTimedOut;
    private final Runnable contentAdaptiveControlRetry = new Runnable() {
        @Override
        public void run() {
            NvConnection connection = conn;
            if (!connected || connection == null || !connection.supportsPiuLinkControl()) {
                return;
            }

            int state = connection.getContentAdaptiveState();
            if (state >= 0) {
                contentAdaptiveControlTimedOut = false;
                LimeLog.info("PiuLink content-adaptive host encoding confirmed: " + state);
                return;
            }

            if (contentAdaptiveAttempts >= CONTENT_ADAPTIVE_MAX_ATTEMPTS) {
                contentAdaptiveControlTimedOut = true;
                LimeLog.warning("PiuLink content-adaptive host encoding confirmation timed out");
                return;
            }

            contentAdaptiveAttempts++;
            if (connection.setContentAdaptiveEncoding(prefConfig.contentAdaptiveEncoding)) {
                LimeLog.info("PiuLink content-adaptive host encoding requested, attempt " +
                        contentAdaptiveAttempts + ", enabled=" +
                        prefConfig.contentAdaptiveEncoding);
            }
            else {
                LimeLog.warning("PiuLink content-adaptive request could not be sent, attempt " +
                        contentAdaptiveAttempts);
            }
            autoBitrateHandler.postDelayed(this, CONTENT_ADAPTIVE_RETRY_MS);
        }
    };
    private final Runnable autoBitrateStableSample = new Runnable() {
        @Override
        public void run() {
            if (connected) {
                long nowMs = android.os.SystemClock.elapsedRealtime();
                boolean ndk = com.limelight.piulink.PiuLinkRustBridge.nativeIsNdkVideoActive();
                long ages = ndk ? com.limelight.piulink.PiuLinkRustBridge.nativeGetNdkFrameAges() : 0;
                long decodeAgeMs = ndk ? ages >> 32 : decoderRenderer.getLastDecodeUnitAgeMs();
                long renderAgeMs = ndk ? (int)ages : decoderRenderer.getLastRenderedFrameAgeMs();
                long connectedForMs = nowMs - streamConnectedAtMs;
                boolean receiveStalled = decodeAgeMs >= 5_000 ||
                        (decodeAgeMs < 0 && connectedForMs >= 5_000);
                boolean renderStalled = renderAgeMs >= 5_000 ||
                        (renderAgeMs < 0 && connectedForMs >= 5_000);
                if (autoBitrateSession != null && MoonBridge.readVideoFrameProgress(videoFrameCounts)) {
                    int missing = videoReceiveWindow.sample(videoFrameCounts[0], videoFrameCounts[1]);
                    if (receiveStalled && missing > 0 && !streamPageStopped) {
                        applyBitrateFeedback(0, missing, missing, (int)(MoonBridge.getEstimatedRttInfo() >> 32), nowMs);
                    }
                }
                if (activityResumed && !streamPageStopped && (receiveStalled || renderStalled)) {
                    if (!videoStallReported) {
                        videoStallReported = true;
                        LimeLog.errEvent("stream.android.video_stalled", "stream",
                                "video stopped after connection", null, null,
                                LimeLog.fields("receive_stalled", receiveStalled,
                                        "render_stalled", renderStalled,
                                        "decode_unit_age_ms", decodeAgeMs,
                                        "render_age_ms", renderAgeMs,
                                        "submitted_age_ms", decoderRenderer.getLastSubmittedFrameAgeMs(),
                                        "render_callback_observed", decoderRenderer.isRenderCallbackObserved(),
                                        "connected_for_ms", connectedForMs));
                    }
                    if (!ndk && !receiveStalled && renderStalled) {
                        decoderRenderer.requestStallRecovery();
                    }
                } else if (!receiveStalled && !renderStalled && videoStallReported) {
                    videoStallReported = false;
                    LimeLog.infoEvent("stream.android.video_resumed", "stream",
                            "video resumed after stall", null, null);
                }
                autoBitrateHandler.postDelayed(this, 5_000);
            }
        }
    };

    private WifiManager.WifiLock highPerfWifiLock;
    private WifiManager.WifiLock lowLatencyWifiLock;

    private boolean connectedToUsbDriverService = false;
    private ServiceConnection usbDriverServiceConnection = new ServiceConnection() {
        @Override
        public void onServiceConnected(ComponentName componentName, IBinder iBinder) {
            UsbDriverService.UsbDriverBinder binder = (UsbDriverService.UsbDriverBinder) iBinder;
            binder.setListener(controllerHandler);
            binder.setStateListener(Game.this);
            binder.start();
            connectedToUsbDriverService = true;
        }

        @Override
        public void onServiceDisconnected(ComponentName componentName) {
            connectedToUsbDriverService = false;
        }
    };

    public static final String EXTRA_HOST = "Host";
    public static final String EXTRA_PORT = "Port";
    public static final String EXTRA_HTTPS_PORT = "HttpsPort";
    public static final String EXTRA_APP_NAME = "AppName";
    public static final String EXTRA_APP_ID = "AppId";
    public static final String EXTRA_UNIQUEID = "UniqueId";
    public static final String EXTRA_PC_UUID = "UUID";
    public static final String EXTRA_PC_NAME = "PcName";
    public static final String EXTRA_APP_HDR = "HDR";
    public static final String EXTRA_SERVER_CERT = "ServerCert";
    public static final String EXTRA_STREAM_WIDTH = "PiuLinkStreamWidth";
    public static final String EXTRA_STREAM_HEIGHT = "PiuLinkStreamHeight";
    public static final String EXTRA_CONFIRMED_SWITCH_FROM = "PiuLinkConfirmedSwitchFrom";
    public static final String EXTRA_SUPER_SCREEN = "PiuLinkSuperScreen";
    public static final String EXTRA_DISPLAY_PREPARATION = "PiuLinkDisplayPreparation";
    Intent replacementStreamIntent;
    public static final String EXTRA_STREAM_FPS = "PiuLinkStreamFps";

    public static volatile Game activeInstance = null;

    public static void onNdkVideoSizeChanged(int width, int height) {
        Game game = activeInstance;
        if (game != null) {
            game.onVideoSizeRendered(width, height);
        }
    }

    public static void onNdkStreamConfigured(int videoFormat, int width, int height, int redrawRate) {
        Game game = activeInstance;
        if (game != null && game.decoderRenderer != null) {
            game.decoderRenderer.onExternalNdkSetup(videoFormat, width, height, redrawRate);
        }
    }

    /** Reopen this device's existing stream window from its app library or shortcut. */
    public static boolean resumeActiveStream(Activity parent, String computerId, int appId, boolean superScreen) {
        Game game = activeInstance;
        if (game == null || !game.connected || game.leavingStream || game.isFinishing() || game.isDestroyed()) {
            return false;
        }
        Intent current = game.getIntent();
        if (superScreen != current.getBooleanExtra(EXTRA_SUPER_SCREEN, false)) return false;
        if (computerId == null || !computerId.equals(current.getStringExtra(EXTRA_PC_UUID))
                || appId != current.getIntExtra(EXTRA_APP_ID, StreamConfiguration.INVALID_APP_ID)) {
            return false;
        }
        parent.startActivity(new Intent(current).addFlags(
                Intent.FLAG_ACTIVITY_REORDER_TO_FRONT | Intent.FLAG_ACTIVITY_SINGLE_TOP));
        return true;
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        restorePendingPresetState(savedInstanceState);
        keySettings = new com.limelight.piulink.KeyboardCustomization(android.preference.PreferenceManager.getDefaultSharedPreferences(this));
        television = UiHelper.isTelevision(this);

        UiHelper.setLocale(this);

        // We don't want a title bar
        requestWindowFeature(Window.FEATURE_NO_TITLE);

        // Full-screen
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_FULLSCREEN);

        // If we're going to use immersive mode, we want to have
        // the entire screen
        getWindow().getDecorView().setSystemUiVisibility(
                View.SYSTEM_UI_FLAG_LAYOUT_STABLE |
                        View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION |
                        View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN);

        getWindow().addFlags(WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN);

        // Listen for UI visibility events
        getWindow().getDecorView().setOnSystemUiVisibilityChangeListener(this);

        // Change volume button behavior
        setVolumeControlStream(AudioManager.STREAM_MUSIC);
        audioManager = (AudioManager) getSystemService(Context.AUDIO_SERVICE);
        requestStreamAudioFocus();
        AndroidAudioRenderer.setNoisyMuted(false);
        registerBecomingNoisyReceiver();

        // Inflate the content
        setContentView(R.layout.activity_game);

        // Start the spinner
        spinner = SpinnerDialog.displayConnection(this, R.string.conn_establishing_title,
                getResources().getString(R.string.conn_establishing_msg), true);

        // Read the stream preferences (with per-host overrides applied)
        String initialHostUuid = currentHostUuid();
        prefConfig = PreferenceConfiguration.readPreferences(this, initialHostUuid);
        hostScreenOffEnabled = com.limelight.preferences.HostStreamPreferences.getBoolean(
                this, initialHostUuid, PREF_HOST_SCREEN_OFF, false);
        lockOnDisconnectEnabled = com.limelight.preferences.HostStreamPreferences.getBoolean(
                this, initialHostUuid, PREF_LOCK_ON_DISCONNECT, false);
        initialPrefWidth = prefConfig.width;
        initialPrefHeight = prefConfig.height;
        initialPrefFps = prefConfig.fps;
        int streamWidth = getIntent().getIntExtra(EXTRA_STREAM_WIDTH, 0);
        int streamHeight = getIntent().getIntExtra(EXTRA_STREAM_HEIGHT, 0);
        if (streamWidth > 0 && streamHeight > 0) {
            prefConfig.smartDisplay = false;
            prefConfig.width = streamWidth;
            prefConfig.height = streamHeight;
            LimeLog.info("Using selected stream resolution " +
                    streamWidth + "x" + streamHeight);
        }
        int streamFps = getIntent().getIntExtra(EXTRA_STREAM_FPS, 0);
        if (streamFps >= 10 && streamFps <= 480) {
            prefConfig.fps = streamFps;
            LimeLog.info("Using selected stream frame rate " + streamFps + " FPS");
        }
        tombstonePrefs = Game.this.getSharedPreferences("DecoderTombstone", 0);
        // Follow the negotiated desktop even on a landscape-native tablet.
        setPreferredOrientationForCurrentDisplay();

        if (prefConfig.stretchVideo || shouldIgnoreInsetsForResolution(prefConfig.width, prefConfig.height)) {
            // Allow the activity to layout under notches if the fill-screen option
            // was turned on by the user or it's a full-screen native resolution
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                getWindow().getAttributes().layoutInDisplayCutoutMode =
                        WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS;
            }
            else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                getWindow().getAttributes().layoutInDisplayCutoutMode =
                        WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
            }
        }

        // Listen for non-touch events on the game surface
        streamView = findViewById(R.id.surfaceView);
        touchCursor = findViewById(R.id.touchpadLocalCursor);
        layoutPrefs = android.preference.PreferenceManager.getDefaultSharedPreferences(this);
        layoutPrefs.registerOnSharedPreferenceChangeListener(keyboardLayoutChange);
        usePcKeyboard = layoutPrefs.getBoolean(StreamLayout.PC, false);
        viewport.setKeepKeyboardZoom(com.limelight.preferences.HostStreamPreferences.getBoolean(
                this, initialHostUuid, StreamLayout.KEEP_KEYBOARD_ZOOM,
                layoutPrefs.getBoolean(StreamLayout.KEEP_KEYBOARD_ZOOM, false)));
        applyCursorSize(StreamLayout.CURSOR_SIZE.read(layoutPrefs));
        streamView.addOnLayoutChangeListener((v,l,t,r,b,ol,ot,oright,ob) -> {
            drawTouchPointer();
            updatePerformanceOverlayGeometry();
        });
        streamView.setOnGenericMotionListener(this);
        streamView.setOnKeyListener(this);
        streamView.setInputCallbacks(this);
        // StreamView exposes an InputConnection for forwarding text to the host. Android TV
        // may interpret that as an invitation to open the IME as soon as the stream gains
        // focus, so keep implicit soft-input display disabled until the user asks for it.
        streamView.setTextInputEnabled(false);

        setupShortcutRail();
        setupVirtualKeysOverlay();
        setupStreamMenu();
        if (shortcutRailItems.getChildCount() > 0) {
            LinearLayout targetCard = streamInputShortcutsCard != null
                    ? streamInputShortcutsCard
                    : createStreamBentoSection(streamMenuPage(StreamMenuTab.INPUT), R.string.stream_section_shortcuts);
            streamInputShortcutsCard = targetCard;
            addStreamBentoRow(targetCard, R.drawable.ic_shortcut_keys,
                    R.string.shortcut_rail_open, true, view -> shortcutRailTrigger.performClick());
        }
        View overlayDecor = getWindow().getDecorView();
        overlayDecorLayoutListener = (v, left, top, right, bottom, oldLeft, oldTop, oldRight, oldBottom) -> {
            int newWidth = right - left;
            int newHeight = bottom - top;
            int smallestWidthDp = getResources().getConfiguration().smallestScreenWidthDp;
            if (newWidth > 0 && newHeight > 0 &&
                    (newWidth != lastResponsiveOverlayWidth ||
                     newHeight != lastResponsiveOverlayHeight ||
                     smallestWidthDp != lastResponsiveOverlaySmallestWidthDp)) {
                v.post(this::applyResponsiveStreamOverlayLayout);
            }
        };
        overlayDecor.addOnLayoutChangeListener(overlayDecorLayoutListener);
        overlayDecor.post(this::applyResponsiveStreamOverlayLayout);
        streamOverlayScrim = findViewById(R.id.streamOverlayScrim);
        streamOverlayScrim.setOnClickListener(view -> {
            releaseActiveShortcutRailChord();
            if (shortcutRailOpen) setShortcutRailOpen(false, true);
            if (streamMenuOpen) setStreamMenuOpen(false, true);
            streamView.requestFocus();
        });
        setupSoftwareKeyboardTracking();

        // Listen for touch events on the background touch view to enable trackpad mode
        // to work on areas outside of the StreamView itself. We use a separate View
        // for this rather than just handling it at the Activity level, because that
        // allows proper touch splitting, which the OSC relies upon.
        View backgroundTouchView = findViewById(R.id.backgroundTouchView);
        backgroundTouchView.setOnTouchListener(this);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            // Request unbuffered input event dispatching for all input classes we handle here.
            // Without this, input events are buffered to be delivered in lock-step with VBlank,
            // artificially increasing input latency while streaming.
            streamView.requestUnbufferedDispatch(
                    InputDevice.SOURCE_CLASS_BUTTON | // Keyboards
                    InputDevice.SOURCE_CLASS_JOYSTICK | // Gamepads
                    InputDevice.SOURCE_CLASS_POINTER | // Touchscreens and mice (w/o pointer capture)
                    InputDevice.SOURCE_CLASS_POSITION | // Touchpads
                    InputDevice.SOURCE_CLASS_TRACKBALL // Mice (pointer capture)
            );
            backgroundTouchView.requestUnbufferedDispatch(
                    InputDevice.SOURCE_CLASS_BUTTON | // Keyboards
                    InputDevice.SOURCE_CLASS_JOYSTICK | // Gamepads
                    InputDevice.SOURCE_CLASS_POINTER | // Touchscreens and mice (w/o pointer capture)
                    InputDevice.SOURCE_CLASS_POSITION | // Touchpads
                    InputDevice.SOURCE_CLASS_TRACKBALL // Mice (pointer capture)
            );
        }

        notificationOverlayView = findViewById(R.id.notificationOverlay);

        performanceOverlayView = findViewById(R.id.performanceOverlay);
        gestureHintView = findViewById(R.id.streamGestureHint);

        inputCaptureProvider = InputCaptureManager.getInputCaptureProvider(this, this);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            streamView.setOnCapturedPointerListener(new View.OnCapturedPointerListener() {
                @Override
                public boolean onCapturedPointer(View view, MotionEvent motionEvent) {
                    return handleMotionEvent(view, motionEvent);
                }
            });
        }

        // Warn the user if they're on a metered connection
        ConnectivityManager connMgr = (ConnectivityManager) getSystemService(Context.CONNECTIVITY_SERVICE);
        if (connMgr.isActiveNetworkMetered()) {
            displayTransientMessage(getResources().getString(R.string.conn_metered));
        }

        // Make sure Wi-Fi is fully powered up
        WifiManager wifiMgr = (WifiManager) getApplicationContext().getSystemService(Context.WIFI_SERVICE);
        try {
            highPerfWifiLock = wifiMgr.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "Moonlight High Perf Lock");
            highPerfWifiLock.setReferenceCounted(false);
            highPerfWifiLock.acquire();

            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                lowLatencyWifiLock = wifiMgr.createWifiLock(WifiManager.WIFI_MODE_FULL_LOW_LATENCY, "Moonlight Low Latency Lock");
                lowLatencyWifiLock.setReferenceCounted(false);
                lowLatencyWifiLock.acquire();
            }
        } catch (SecurityException e) {
            // Some Samsung Galaxy S10+/S10e devices throw a SecurityException from
            // WifiLock.acquire() even though we have android.permission.WAKE_LOCK in our manifest.
            e.printStackTrace();
        }

        appName = Game.this.getIntent().getStringExtra(EXTRA_APP_NAME);
        pcName = Game.this.getIntent().getStringExtra(EXTRA_PC_NAME);

        String host = Game.this.getIntent().getStringExtra(EXTRA_HOST);
        connectionRouteLabel = com.limelight.computers.DirectInviteTunnel.isEndpoint(host)
                ? R.string.route_invitation
                : NetHelper.isPrivateHostAddress(host) ? R.string.route_lan : R.string.route_address;
        spinner.setMessage(getString(R.string.connection_progress_detail,
                getString(connectionRouteLabel), getString(R.string.conn_establishing_msg)));
        if (com.limelight.computers.DirectInviteTunnel.isEndpoint(host) && NetHelper.isActiveNetworkVpn(this)) {
            inviteRouteStatus = getString(com.limelight.computers.DirectInviteTunnel.routeLabel(host));
        }
        prefConfig.preferAv1ForAuto = AutoCodecPolicy.preferAv1(host, prefConfig.width, prefConfig.height,
                connMgr.isActiveNetworkMetered());
        LimeLog.info("PiuLink automatic codec mode: " +
                (prefConfig.preferAv1ForAuto ? "efficiency (AV1 when hardware-capable)" : "balanced (HEVC/H.264)"));
        int port = Game.this.getIntent().getIntExtra(EXTRA_PORT, NvHTTP.DEFAULT_HTTP_PORT);
        int httpsPort = Game.this.getIntent().getIntExtra(EXTRA_HTTPS_PORT, 0); // 0 is treated as unknown
        int appId = Game.this.getIntent().getIntExtra(EXTRA_APP_ID, StreamConfiguration.INVALID_APP_ID);
        String uniqueId = Game.this.getIntent().getStringExtra(EXTRA_UNIQUEID);
        String pcUuid = Game.this.getIntent().getStringExtra(EXTRA_PC_UUID);
        inviteRecovery = DirectInviteTunnel.captureRecovery(host, pcUuid);
        boolean appSupportsHdr = Game.this.getIntent().getBooleanExtra(EXTRA_APP_HDR, false);
        byte[] derCertData = Game.this.getIntent().getByteArrayExtra(EXTRA_SERVER_CERT);

        app = new NvApp(appName != null ? appName : "app", appId, appSupportsHdr);
        if (app.hasDesktopName() && prefConfig.touchscreenTrackpad && com.limelight.computers.DirectInviteTunnel.isEndpoint(host) &&
                !com.limelight.preferences.HostStreamPreferences.has(this, pcUuid, "checkbox_local_cursor") &&
                !android.preference.PreferenceManager.getDefaultSharedPreferences(this).contains("checkbox_local_cursor"))
            prefConfig.localCursor = true;

        try {
            if (derCertData != null) {
                serverCert = (X509Certificate) CertificateFactory.getInstance("X.509")
                        .generateCertificate(new ByteArrayInputStream(derCertData));
            }
        } catch (CertificateException e) {
            e.printStackTrace();
        }

        if (appId == StreamConfiguration.INVALID_APP_ID) {
            finish();
            return;
        }

        if (prefConfig.autoBitrate) {
            autoBitrateSession = new AutoBitrateManager(this).beginSession(
                    host, prefConfig.saveDataOnMeteredNetwork,
                    prefConfig.width, prefConfig.height, prefConfig.fps, prefConfig.autoBitrateMode);
            LimeLog.info("Auto bitrate initial target " + autoBitrateSession.getSelectedKbps() +
                    " Kbps, bandwidth budget=" + autoBitrateSession.getCeilingKbps() + " Kbps" +
                    " route=" + autoBitrateSession.getRoute() +
                    " vpnInvite=" + autoBitrateSession.isVpnInvite() +
                    " downstreamEstimate=" + autoBitrateSession.getDownstreamEstimateKbps() + " Kbps");
            prefConfig.bitrate = autoBitrateSession.getSelectedKbps();
        }

        // Initialize the MediaCodec helper before creating the decoder
        GlPreferences glPrefs = GlPreferences.readPreferences(this);
        MediaCodecHelper.initialize(this, glPrefs.glRenderer);

        // Check if the user has enabled HDR
        boolean willStreamHdr = false;
        if (prefConfig.enableHdr) {
            // Start our HDR checklist
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
                Display display = getWindowManager().getDefaultDisplay();
                Display.HdrCapabilities hdrCaps = display.getHdrCapabilities();

                // We must now ensure our display is compatible with HDR10
                if (hdrCaps != null) {
                    // getHdrCapabilities() returns null on Lenovo Lenovo Mirage Solo (vega), Android 8.0
                    for (int hdrType : hdrCaps.getSupportedHdrTypes()) {
                        if (hdrType == Display.HdrCapabilities.HDR_TYPE_HDR10) {
                            willStreamHdr = true;
                            break;
                        }
                    }
                }

                if (!willStreamHdr) {
                    // Nope, no HDR for us :(
                    Toast.makeText(this, "Display does not support HDR10", Toast.LENGTH_LONG).show();
                }
            }
            else {
                Toast.makeText(this, "HDR requires Android 7.0 or later", Toast.LENGTH_LONG).show();
            }
        }

// Restore 3-state HUD mode (off / simple / detailed)
        SharedPreferences hudPrefs = android.preference.PreferenceManager.getDefaultSharedPreferences(this);
        hudMode = HudPreferences.getMode(hudPrefs);
        HudPreferences.setMode(hudPrefs, hudMode);
        prefConfig.enablePerfOverlay = hudMode != HUD_MODE_OFF;
        if (hudMode == HUD_MODE_DETAILED) {
            LimeLog.infoEvent("stream.hud.detailed_log_started", "stream-hud",
                    "高级 HUD 已恢复，自动开始记录串流详细日志", null, null);
        }
        performanceOverlayView.setClickable(true);
        performanceOverlayView.setOnClickListener(v -> cyclePerformanceOverlayMode());
        if (hudMode != HUD_MODE_OFF) {
            performanceOverlayView.setVisibility(View.VISIBLE);
            updatePerformanceOverlayGeometry();
            startHudTicker();
            refreshRustHudNow(false);
        }
        // setupStreamMenu()/setupShortcutRail() ran before hudMode was restored above,
        // so their picker, quick tile and right-dock HUD button were initialized as Off.
        // Re-sync them now so the saved HUD mode and every HUD control agree on first open.
        updateStreamMenuSettingStates();
        refreshRightDock();

        decoderRenderer = new MediaCodecDecoderRenderer(
                this,
                prefConfig,
                new CrashListener() {
                    @Override
                    public void notifyCrash(Exception e) {
                        // The MediaCodec instance is going down due to a crash
                        // let's tell the user something when they open the app again

                        // We must use commit because the app will crash when we return from this function
                        tombstonePrefs.edit().putInt("CrashCount", tombstonePrefs.getInt("CrashCount", 0) + 1).commit();
                        reportedCrash = true;
                    }
                },
                tombstonePrefs.getInt("CrashCount", 0),
                connMgr.isActiveNetworkMetered(),
                willStreamHdr,
                glPrefs.glRenderer,
                this);

        // Don't stream HDR if the decoder can't support it
        if (willStreamHdr && !decoderRenderer.isHevcMain10Hdr10Supported() && !decoderRenderer.isAv1Main10Supported()) {
            willStreamHdr = false;
            Toast.makeText(this, "Decoder does not support HDR10 profile", Toast.LENGTH_LONG).show();
        }

        // Display a message to the user if HEVC was forced on but we still didn't find a decoder
        if (prefConfig.videoFormat == PreferenceConfiguration.FormatOption.FORCE_HEVC && !decoderRenderer.isHevcSupported()) {
            Toast.makeText(this, "No HEVC decoder found", Toast.LENGTH_LONG).show();
        }

        // Display a message to the user if AV1 was forced on but we still didn't find a decoder
        if (prefConfig.videoFormat == PreferenceConfiguration.FormatOption.FORCE_AV1 && !decoderRenderer.isAv1Supported()) {
            Toast.makeText(this, "No AV1 decoder found", Toast.LENGTH_LONG).show();
        }

        // H.264 is always supported
        int supportedVideoFormats = MoonBridge.VIDEO_FORMAT_H264;
        if (decoderRenderer.isHevcSupported()) {
            supportedVideoFormats |= MoonBridge.VIDEO_FORMAT_H265;
            if (willStreamHdr && decoderRenderer.isHevcMain10Hdr10Supported()) {
                supportedVideoFormats |= MoonBridge.VIDEO_FORMAT_H265_MAIN10;
            }
        }
        if (decoderRenderer.isAv1Supported()) {
            supportedVideoFormats |= MoonBridge.VIDEO_FORMAT_AV1_MAIN8;
            if (willStreamHdr && decoderRenderer.isAv1Main10Supported()) {
                supportedVideoFormats |= MoonBridge.VIDEO_FORMAT_AV1_MAIN10;
            }
        }

        int gamepadMask = ControllerHandler.getAttachedControllerMask(this);
        if (!prefConfig.multiController) {
            // Always set gamepad 1 present for when multi-controller is
            // disabled for games that don't properly support detection
            // of gamepads removed and replugged at runtime.
            gamepadMask = 1;
        }
        if (prefConfig.onscreenController) {
            // If we're using OSC, always set at least gamepad 1.
            gamepadMask |= 1;
        }

        // Set to the optimal mode for streaming
        float displayRefreshRate = prepareDisplayForRendering();
        LimeLog.info("Display refresh rate: "+displayRefreshRate);

        // If the user requested frame pacing using a capped FPS, we will need to change our
        // desired FPS setting here in accordance with the active display refresh rate.
        int roundedRefreshRate = Math.round(displayRefreshRate);
        int chosenFrameRate = prefConfig.fps;
        if (prefConfig.framePacing == PreferenceConfiguration.FRAME_PACING_CAP_FPS) {
            if (prefConfig.fps >= roundedRefreshRate) {
                if (prefConfig.fps > roundedRefreshRate + 3) {
                    // Use frame drops when rendering above the screen frame rate
                    prefConfig.framePacing = PreferenceConfiguration.FRAME_PACING_BALANCED;
                    LimeLog.info("Using drop mode for FPS > Hz");
                } else if (roundedRefreshRate <= 49) {
                    // Let's avoid clearly bogus refresh rates and fall back to legacy rendering
                    prefConfig.framePacing = PreferenceConfiguration.FRAME_PACING_BALANCED;
                    LimeLog.info("Bogus refresh rate: " + roundedRefreshRate);
                }
                else {
                    chosenFrameRate = roundedRefreshRate - 1;
                    LimeLog.info("Adjusting FPS target for screen to " + chosenFrameRate);
                }
            }
        }

        int confirmedSwitchFrom = savedInstanceState == null ? getIntent().getIntExtra(EXTRA_CONFIRMED_SWITCH_FROM, 0) : 0;
        getIntent().removeExtra(EXTRA_CONFIRMED_SWITCH_FROM);
        StreamConfiguration config = new StreamConfiguration.Builder()
                .setConfirmedSwitchFrom(confirmedSwitchFrom)
                .setResolution(prefConfig.width, prefConfig.height)
                .setDisplayPreparationId(getIntent().getStringExtra(EXTRA_DISPLAY_PREPARATION))
                .setLaunchRefreshRate(prefConfig.fps)
                .setRefreshRate(chosenFrameRate)
                .setApp(app)
                .setBitrate(prefConfig.bitrate)
                .setEnableSops(prefConfig.smartDisplay || prefConfig.enableSops)
                .enableAdaptiveResolution(prefConfig.smartDisplay)
                .enableLocalAudioPlayback(prefConfig.playHostAudio)
                .setMaxPacketSize(com.limelight.computers.DirectInviteTunnel.isEndpoint(host) ? 1024 : 1392)
                .setRemoteConfiguration(com.limelight.computers.DirectInviteTunnel.isEndpoint(host) ?
                        StreamConfiguration.STREAM_CFG_REMOTE : StreamConfiguration.STREAM_CFG_AUTO)
                .setSupportedVideoFormats(supportedVideoFormats)
                .setHostGamepadMode(prefConfig.hostGamepadMode)
                .setAttachedGamepadMask(gamepadMask)
                .setClientRefreshRateX100((int)(displayRefreshRate * 100))
                .setAudioConfiguration(prefConfig.audioConfiguration)
                .setColorSpace(decoderRenderer.getPreferredColorSpace())
                .setColorRange(decoderRenderer.getPreferredColorRange())
                .setPersistGamepadsAfterDisconnect(!prefConfig.multiController)
                .build();

        // Initialize the connection
        conn = new NvConnection(getApplicationContext(),
                new ComputerDetails.AddressTuple(host, port),
                httpsPort, uniqueId, config,
                PlatformBinding.getCryptoProvider(this), serverCert, pcUuid);
        conn.prelaunchApp(this);
        controllerHandler = new ControllerHandler(this, conn, this, prefConfig);
        keyboardTranslator = new KeyboardTranslator();

        InputManager inputManager = (InputManager) getSystemService(Context.INPUT_SERVICE);
        inputManager.registerInputDeviceListener(keyboardTranslator, null);
        inputManager.registerInputDeviceListener(gamepadDeviceCleanupListener, null);

        String sessionId = resolveMicrophoneSessionId();
        if (serverCert != null) {
            inputHints = new com.limelight.piulink.SessionInputHints(this, host, sessionId, pcUuid, serverCert, prefConfig.requestedMicrophoneBackend,
                    new com.limelight.piulink.SessionInputHints.Listener() {
                        public boolean canShowKeyboard() { return UiHelper.isTouchscreenClient(Game.this) && canAutoShowKeyboard(); }
                        public void showKeyboard() { openSoftwareKeyboard(true); }
                        public void viewportPosition(float x, float y, boolean caret, long requestedAt) {
                            if (!caret && touchCursorAck && !touchPointerKnown && Float.isFinite(x) && Float.isFinite(y)) {
                                touchPointerX = .5f + (x - .5f) * captureFractionX;
                                touchPointerY = .5f + (y - .5f) * captureFractionY;
                                touchPointerKnown = true;
                                drawTouchPointer();
                                updatePointerTracking();
                            }
                            if (pinching || threeFingerPanning) return;
                            if (!caret && requestedAt <= lastLocalViewportMotion) return;
                            viewport.position(0.5f + (x - 0.5f) * captureFractionX,
                                    0.5f + (y - 0.5f) * captureFractionY, caret);
                            if (caret) applyViewport();
                            else animatePointerPan(false);
                        }
                        public void microphoneUse(boolean active, Boolean supported, boolean checked) {
                            boolean capabilityChanged = (checked && !microphoneStatusChecked) ||
                                    (supported != null && !supported.equals(hostMicrophoneSupported));
                            if (checked) microphoneStatusChecked = true;
                            if (supported != null) hostMicrophoneSupported = supported;
                            if (!hostMicAvailable()) {
                                hostUsingMicrophone = false;
                                if (micPermissionPending || remoteMic != null) stopRemoteMicrophone();
                                updateMicControls();
                                return;
                            }
                            boolean changed = hostUsingMicrophone != active;
                            hostUsingMicrophone = active;
                            if (changed && active && canSendRemoteText()) {
                                Toast.makeText(Game.this, R.string.host_mic_in_use, Toast.LENGTH_LONG).show();
                            }
                            if (!active) {
                                demandMuted = false;
                                if (demandCapture) stopRemoteMicrophone();
                            } else if (autoMicEnabled(Game.this, getIntent().getStringExtra(EXTRA_PC_UUID)) && !demandMuted && remoteMic == null && !micPermissionPending &&
                                    canSendRemoteText() && checkCallingOrSelfPermission(android.Manifest.permission.RECORD_AUDIO)
                                    == PackageManager.PERMISSION_GRANTED) {
                                demandCapture = true;
                                toggleRemoteMicrophone();
                            }
                            if (changed || capabilityChanged) updateMicControls();
                        }
                    });
        }
        initializeTouchContexts();
        gyroMouseController = new GyroMouseController(this, (dx, dy) -> {
            if (conn != null && connected && !streamMenuOpen && !shortcutRailOpen && !leavingStream && !inPictureInPicture()) {
                conn.sendMouseMove(dx, dy);
            }
        });
        applyGyroMousePreferences();

        if (prefConfig.onscreenController) {
            // create virtual onscreen controller
            virtualController = new VirtualController(controllerHandler,
                    (FrameLayout)streamView.getParent(),
                    this);
            virtualController.setLayoutSavedListener(() ->
                    persistActiveVirtualPresetData(VirtualControlPresetStore.Kind.GAMEPAD));
            virtualController.setRightStickMouseLook(prefConfig.oscRightStickMouseLook);
            virtualController.setMouseLookListener((dx, dy) -> {
                if (conn != null) {
                    conn.sendMouseMove(dx, dy);
                }
            });
            virtualController.refreshLayout();
            virtualController.show();
        }

        if (prefConfig.usbDriver) {
            // Start the USB driver
            bindService(new Intent(this, UsbDriverService.class),
                    usbDriverServiceConnection, Service.BIND_AUTO_CREATE);
        }

        if (!decoderRenderer.isAvcSupported()) {
            if (spinner != null) {
                spinner.dismiss();
                spinner = null;
            }

            // If we can't find an AVC decoder, we can't proceed
            Dialog.displayDialog(this, R.string.conn_error_title,
                    "This device or ROM doesn't support hardware accelerated H.264 playback.", true);
            return;
        }

        // The connection will be started when the surface gets created
        activeInstance = this;
        streamView.getHolder().addCallback(this);
    }

    private String currentHostUuid() {
        Intent intent = getIntent();
        return intent != null ? intent.getStringExtra(EXTRA_PC_UUID) : null;
    }

    private int currentOrientationMode() {
        int fallback = layoutPrefs != null ? StreamLayout.orientationMode(layoutPrefs) : StreamLayout.ORIENTATION_STREAM_DEFAULT;
        return com.limelight.preferences.HostStreamPreferences.getInt(
                this, currentHostUuid(), StreamLayout.ORIENTATION_MODE, fallback);
    }

    private void setPreferredOrientationForCurrentDisplay() {
        if (layoutPrefs != null) {
            int mode = currentOrientationMode();
            if (mode == StreamLayout.ORIENTATION_SYSTEM_AUTO) {
                setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_FULL_USER);
                return;
            }
            if (mode == StreamLayout.ORIENTATION_LANDSCAPE) {
                setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_USER_LANDSCAPE);
                return;
            }
            if (mode == StreamLayout.ORIENTATION_PORTRAIT) {
                setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_USER_PORTRAIT);
                return;
            }
        }
        if (PreferenceConfiguration.usePortraitStream(prefConfig.width, prefConfig.height, television)) {
            setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_USER_PORTRAIT);
            return;
        }
        Display display = getWindowManager().getDefaultDisplay();

        // For semi-square displays, we use more complex logic to determine which orientation to use (if any)
        if (PreferenceConfiguration.isSquarishScreen(display)) {
            int desiredOrientation = Configuration.ORIENTATION_UNDEFINED;

            // OSC doesn't properly support portrait displays, so don't use it in portrait mode by default
            if (prefConfig.onscreenController) {
                desiredOrientation = Configuration.ORIENTATION_LANDSCAPE;
            }

            // For native resolution, we will lock the orientation to the one that matches the specified resolution
            if (PreferenceConfiguration.isNativeResolution(prefConfig.width, prefConfig.height)) {
                if (prefConfig.width > prefConfig.height) {
                    desiredOrientation = Configuration.ORIENTATION_LANDSCAPE;
                }
                else {
                    desiredOrientation = Configuration.ORIENTATION_PORTRAIT;
                }
            }

            if (desiredOrientation == Configuration.ORIENTATION_LANDSCAPE) {
                setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_USER_LANDSCAPE);
            }
            else if (desiredOrientation == Configuration.ORIENTATION_PORTRAIT) {
                setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_USER_PORTRAIT);
            }
            else {
                // If we don't have a reason to lock to portrait or landscape, allow any orientation
                setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_FULL_USER);
            }
        }
        else {
            // Keep the regular landscape policy for wide streams and TVs.
            setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_USER_LANDSCAPE);
        }
    }

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);

        // Set requested orientation for possible new screen size
        setPreferredOrientationForCurrentDisplay();

        // Refresh stream overlay drawer/rail sizing immediately on rotation or fold/unfold.
        View configDecor = getWindow().getDecorView();
        if (configDecor.getWidth() > 0 && configDecor.getHeight() > 0) {
            applyResponsiveStreamOverlayLayout();
        }
        configDecor.post(this::applyResponsiveStreamOverlayLayout);
        if (virtualControlsPresetManager != null) virtualControlsPresetManager.onContainerChanged();

        if (virtualController != null) {
            // Refresh layout of OSC for possible new screen size
            virtualController.refreshLayout();
        }
        if (pcKeyboardVisible()) {
            bindPcKeyboard();
            sizePcKeyboard(getWindow().getDecorView().getWidth());
        }

        // Hide or restore on-screen overlays in PiP mode
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            syncPipOverlayState(inPictureInPicture());
        }

    }

    private void syncPipOverlayState(boolean inPip) {
        if (inPip) {
            isHidingOverlays = true;
            if (streamMenuOpen) setStreamMenuOpen(false, false);
            if (shortcutRailOpen) setShortcutRailOpen(false, false);
            hidePcKeyboard();
            updateBottomShortcuts();
            updateCompactImeHideKeyboardPill(false);

            if (virtualController != null) {
                virtualController.hide();
            }
            if (virtualKeyOverlay != null) {
                virtualKeyOverlay.releaseAllInputs();
                virtualKeyOverlay.setHiddenForSystem(true);
            }

            if (performanceOverlayView != null) performanceOverlayView.setVisibility(View.GONE);
            if (notificationOverlayView != null) notificationOverlayView.setVisibility(View.GONE);
            if (streamToastPill != null) streamToastPill.setVisibility(View.GONE);
            View onboarding = findViewById(R.id.streamOnboardingBanner);
            if (onboarding != null) onboarding.setVisibility(View.GONE);
            cancelGestureHint();
            hideTouchPointer();
            if (shortcutRail != null) {
                shortcutRail.animate().cancel();
                shortcutRail.setVisibility(View.GONE);
            }
            if (shortcutRailHandle != null) {
                shortcutRailHandle.setVisibility(View.GONE);
            }
            View dockContainer = rightDockContainer();
            if (dockContainer != null) {
                dockContainer.setVisibility(View.GONE);
            }
            if (streamMenuHandle != null) streamMenuHandle.setVisibility(View.GONE);
            if (streamMenuPanel != null) streamMenuPanel.setVisibility(View.GONE);
            if (streamOverlayScrim != null) streamOverlayScrim.setVisibility(View.GONE);
            if (micBadge != null) micBadge.setVisibility(View.GONE);
            detachStreamDisplayControls();

            if (controllerHandler != null) {
                controllerHandler.disableSensors();
            }
            syncGyroMouseState();
            UiHelper.notifyStreamEnteringPiP(this);
        } else {
            isHidingOverlays = false;
            updateBottomShortcuts();

            if (virtualController != null && prefConfig != null && prefConfig.onscreenController) {
                virtualController.show();
            }
            if (virtualKeyOverlay != null) {
                virtualKeyOverlay.setHiddenForSystem(false);
            }

            if (performanceOverlayView != null && hudMode != HUD_MODE_OFF && !streamMenuOpen && performanceOverlayView.hasRows()) {
                performanceOverlayView.setVisibility(View.VISIBLE);
                updatePerformanceOverlayGeometry();
            }

            if (notificationOverlayView != null) {
                notificationOverlayView.setVisibility(requestedNotificationOverlayVisibility);
            }
            restoreShortcutRailVisibility();
            if (streamMenuHandle != null) {
                streamMenuHandle.setVisibility(
                        (streamMenuOpen || (layoutPrefs != null && StreamLayout.leftHandleHidden(layoutPrefs)))
                                ? View.GONE : View.VISIBLE);
            }
            if (streamMenuPanel != null && streamMenuOpen) {
                streamMenuPanel.setVisibility(View.VISIBLE);
                attachStreamDisplayControls();
            }
            updateMicControls();

            if (controllerHandler != null) {
                controllerHandler.enableSensors();
            }
            syncGyroMouseState();
            UiHelper.notifyStreamExitingPiP(this);
        }
    }

    @TargetApi(Build.VERSION_CODES.O)
    private PictureInPictureParams getPictureInPictureParams(boolean autoEnter) {
        PictureInPictureParams.Builder builder =
                new PictureInPictureParams.Builder()
                        .setAspectRatio(pictureInPictureAspectRatio());
        if (streamView != null) {
            builder.setSourceRectHint(new Rect(
                    streamView.getLeft(), streamView.getTop(),
                    streamView.getRight(), streamView.getBottom()));
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            builder.setAutoEnterEnabled(autoEnter);
            builder.setSeamlessResizeEnabled(true);
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            if (appName != null) {
                builder.setTitle(appName);
                if (pcName != null) {
                    builder.setSubtitle(pcName);
                }
            }
            else if (pcName != null) {
                builder.setTitle(pcName);
            }
        }

        return builder.build();
    }

    private Rational pictureInPictureAspectRatio() {
        int width = Math.max(1, prefConfig.width), height = Math.max(1, prefConfig.height);
        if ((long)width * 100 > (long)height * 239) return new Rational(239, 100);
        if ((long)height * 100 > (long)width * 239) return new Rational(100, 239);
        return new Rational(width, height);
    }

    private void updatePipAutoEnter() {
        if (isDestroyed() || isFinishing()) {
            autoEnterPip = false;
            return;
        }
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O ||
                !getPackageManager().hasSystemFeature(PackageManager.FEATURE_PICTURE_IN_PICTURE)) {
            autoEnterPip = false;
            return;
        }

        // Keep the established transport alive while the user briefly switches apps. Explicit
        // Back navigation still ends the Sunshine session in onBackPressed().
        boolean autoEnter = prefConfig != null && prefConfig.enablePip && connected && !leavingStream
                && !micPermissionPending && !notificationPermissionPending && !inStreamSettingsOpen
                && suppressPipRefCount == 0;

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            try {
                setPictureInPictureParams(getPictureInPictureParams(autoEnter));
            } catch (IllegalStateException | IllegalArgumentException e) {
                LimeLog.warning("updatePipAutoEnter skipped: " + e.getMessage());
                autoEnterPip = false;
            }
        }
        else {
            autoEnterPip = autoEnter;
        }
    }

    public void setMetaKeyCaptureState(boolean enabled) {
        // This uses custom APIs present on some Samsung devices to allow capture of
        // meta key events while streaming.
        try {
            Class<?> semWindowManager = Class.forName("com.samsung.android.view.SemWindowManager");
            Method getInstanceMethod = semWindowManager.getMethod("getInstance");
            Object manager = getInstanceMethod.invoke(null);

            if (manager != null) {
                Class<?>[] parameterTypes = new Class<?>[2];
                parameterTypes[0] = ComponentName.class;
                parameterTypes[1] = boolean.class;
                Method requestMetaKeyEventMethod = semWindowManager.getDeclaredMethod("requestMetaKeyEvent", parameterTypes);
                requestMetaKeyEventMethod.invoke(manager, this.getComponentName(), enabled);
            }
            else {
                LimeLog.warning("SemWindowManager.getInstance() returned null");
            }
        } catch (ClassNotFoundException e) {
            e.printStackTrace();
        } catch (NoSuchMethodException e) {
            e.printStackTrace();
        } catch (InvocationTargetException e) {
            e.printStackTrace();
        } catch (IllegalAccessException e) {
            e.printStackTrace();
        }
    }

    @Override
    public void onUserLeaveHint() {
        super.onUserLeaveHint();
        maybeArmAltSwitchAccessibilityHint();

        if (prefConfig.enablePip && connected && !leavingStream && !micPermissionPending
                && !notificationPermissionPending && !inStreamSettingsOpen && suppressPipRefCount == 0 &&
                Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            try {
                backgroundTransitionRequested = enterPictureInPictureMode(
                        getPictureInPictureParams(false));
                if (backgroundTransitionRequested) {
                    syncPipOverlayState(true);
                    startBackgroundStreamService();
                    return;
                }
            }
            catch (IllegalStateException | IllegalArgumentException exception) {
                LimeLog.warning("Unable to enter background PiP: " + exception.getMessage());
            }
        }

        // PiP is only supported on Oreo and later, and we don't need to manually enter PiP on
        // Android S and later. On Android R, we will use onPictureInPictureRequested() instead.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            if (autoEnterPip) {
                try {
                    // This has thrown all sorts of weird exceptions on Samsung devices
                    // running Oreo. Just eat them and close gracefully on leave, rather
                    // than crashing.
                    enterPictureInPictureMode(getPictureInPictureParams(false));
                } catch (Exception e) {
                    e.printStackTrace();
                }
            }
        }
    }

    @Override
    @TargetApi(Build.VERSION_CODES.R)
    public boolean onPictureInPictureRequested() {
        // Enter PiP when requested unless we're on Android 12 which supports auto-enter.
        if (autoEnterPip && Build.VERSION.SDK_INT < Build.VERSION_CODES.S) {
            enterPictureInPictureMode(getPictureInPictureParams(false));
        }
        return true;
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus) startGrantedMicrophone();

        // We can't guarantee the state of modifiers keys which may have
        // lifted while focus was not on us. Clear the modifier state.
        if (!hasFocus) {
            // Keep remoteMic running across in-app dialogs / system volume HUD;
            // onPause() / onStop() / onPictureInPictureModeChanged(true) still stop it when leaving Game.
            releaseForwardedKeys();
            neutralizeRemoteGamepads();
            if (virtualKeyOverlay != null) {
                virtualKeyOverlay.releaseAllInputs();
            }
            if (inputHints != null) inputHints.cancelTap();
        }
        syncKeyboardOwner();

        // With Android native pointer capture, capture is lost when focus is lost,
        // so it must be requested again when focus is regained.
        inputCaptureProvider.onWindowFocusChanged(hasFocus);
        if (!hasFocus) {
            relativeMouseMotion.reset();
            externalTrackpadScroll.reset();
        }
    }

    private boolean isRefreshRateEqualMatch(float refreshRate) {
        return refreshRate >= prefConfig.fps &&
                refreshRate <= prefConfig.fps + 3;
    }

    private boolean isRefreshRateGoodMatch(float refreshRate) {
        return refreshRate >= prefConfig.fps &&
                Math.round(refreshRate) % prefConfig.fps <= 3;
    }

    private boolean shouldIgnoreInsetsForResolution(int width, int height) {
        // Never ignore insets for non-native resolutions
        if (!PreferenceConfiguration.isNativeResolution(width, height)) {
            return false;
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            Display display = getWindowManager().getDefaultDisplay();
            for (Display.Mode candidate : display.getSupportedModes()) {
                // Ignore insets if this is an exact match for the display resolution
                if ((width == candidate.getPhysicalWidth() && height == candidate.getPhysicalHeight()) ||
                        (height == candidate.getPhysicalWidth() && width == candidate.getPhysicalHeight())) {
                    return true;
                }
            }
        }

        return false;
    }

    private boolean mayReduceRefreshRate() {
        return prefConfig.framePacing == PreferenceConfiguration.FRAME_PACING_CAP_FPS ||
                prefConfig.framePacing == PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS ||
                (prefConfig.framePacing == PreferenceConfiguration.FRAME_PACING_BALANCED && prefConfig.reduceRefreshRate);
    }

    private float prepareDisplayForRendering() {
        Display display = getWindowManager().getDefaultDisplay();
        WindowManager.LayoutParams windowLayoutParams = getWindow().getAttributes();
        float displayRefreshRate;

        // On M, we can explicitly set the optimal display mode
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            Display.Mode bestMode = display.getMode();
            boolean isNativeResolutionStream = PreferenceConfiguration.isNativeResolution(prefConfig.width, prefConfig.height);
            boolean refreshRateIsGood = isRefreshRateGoodMatch(bestMode.getRefreshRate());
            boolean refreshRateIsEqual = isRefreshRateEqualMatch(bestMode.getRefreshRate());

            LimeLog.info("Current display mode: "+bestMode.getPhysicalWidth()+"x"+
                    bestMode.getPhysicalHeight()+"x"+bestMode.getRefreshRate());

            for (Display.Mode candidate : display.getSupportedModes()) {
                boolean refreshRateReduced = candidate.getRefreshRate() < bestMode.getRefreshRate();
                boolean resolutionReduced = candidate.getPhysicalWidth() < bestMode.getPhysicalWidth() ||
                        candidate.getPhysicalHeight() < bestMode.getPhysicalHeight();
                boolean resolutionFitsStream = candidate.getPhysicalWidth() >= prefConfig.width &&
                        candidate.getPhysicalHeight() >= prefConfig.height;

                LimeLog.info("Examining display mode: "+candidate.getPhysicalWidth()+"x"+
                        candidate.getPhysicalHeight()+"x"+candidate.getRefreshRate());

                if (candidate.getPhysicalWidth() > 4096 && prefConfig.width <= 4096) {
                    // Avoid resolutions options above 4K to be safe
                    continue;
                }

                // On non-4K streams, we force the resolution to never change unless it's above
                // 60 FPS, which may require a resolution reduction due to HDMI bandwidth limitations,
                // or it's a native resolution stream.
                if (prefConfig.width < 3840 && prefConfig.fps <= 60 && !isNativeResolutionStream) {
                    if (display.getMode().getPhysicalWidth() != candidate.getPhysicalWidth() ||
                            display.getMode().getPhysicalHeight() != candidate.getPhysicalHeight()) {
                        continue;
                    }
                }

                // Make sure the resolution doesn't regress unless if it's over 60 FPS
                // where we may need to reduce resolution to achieve the desired refresh rate.
                if (resolutionReduced && !(prefConfig.fps > 60 && resolutionFitsStream)) {
                    continue;
                }

                if (mayReduceRefreshRate() && refreshRateIsEqual && !isRefreshRateEqualMatch(candidate.getRefreshRate())) {
                    // If we had an equal refresh rate and this one is not, skip it. In min latency
                    // mode, we want to always prefer the highest frame rate even though it may cause
                    // microstuttering.
                    continue;
                }
                else if (refreshRateIsGood) {
                    // We've already got a good match, so if this one isn't also good, it's not
                    // worth considering at all.
                    if (!isRefreshRateGoodMatch(candidate.getRefreshRate())) {
                        continue;
                    }

                    if (mayReduceRefreshRate()) {
                        // User asked for the lowest possible refresh rate, so don't raise it if we
                        // have a good match already
                        if (candidate.getRefreshRate() > bestMode.getRefreshRate()) {
                            continue;
                        }
                    }
                    else {
                        // User asked for the highest possible refresh rate, so don't reduce it if we
                        // have a good match already
                        if (refreshRateReduced) {
                            continue;
                        }
                    }
                }
                else if (!isRefreshRateGoodMatch(candidate.getRefreshRate())) {
                    // We didn't have a good match and this match isn't good either, so just don't
                    // reduce the refresh rate.
                    if (refreshRateReduced) {
                        continue;
                    }
                } else {
                    // We didn't have a good match and this match is good. Prefer this refresh rate
                    // even if it reduces the refresh rate. Lowering the refresh rate can be beneficial
                    // when streaming a 60 FPS stream on a 90 Hz device. We want to select 60 Hz to
                    // match the frame rate even if the active display mode is 90 Hz.
                }

                bestMode = candidate;
                refreshRateIsGood = isRefreshRateGoodMatch(candidate.getRefreshRate());
                refreshRateIsEqual = isRefreshRateEqualMatch(candidate.getRefreshRate());
            }

            LimeLog.info("Best display mode: "+bestMode.getPhysicalWidth()+"x"+
                    bestMode.getPhysicalHeight()+"x"+bestMode.getRefreshRate());

            // Only apply new window layout parameters if we've actually changed the display mode
            if (display.getMode().getModeId() != bestMode.getModeId()) {
                // If we only changed refresh rate and we're on an OS that supports Surface.setFrameRate()
                // use that instead of using preferredDisplayModeId to avoid the possibility of triggering
                // bugs that can cause the system to switch from 4K60 to 4K24 on Chromecast 4K.
                if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S ||
                        display.getMode().getPhysicalWidth() != bestMode.getPhysicalWidth() ||
                        display.getMode().getPhysicalHeight() != bestMode.getPhysicalHeight()) {
                    // Apply the display mode change
                    windowLayoutParams.preferredDisplayModeId = bestMode.getModeId();
                    getWindow().setAttributes(windowLayoutParams);
                }
                else {
                    LimeLog.info("Using setFrameRate() instead of preferredDisplayModeId due to matching resolution");
                }
            }
            else {
                LimeLog.info("Current display mode is already the best display mode");
            }

            displayRefreshRate = bestMode.getRefreshRate();
        }
        // On L, we can at least tell the OS that we want a refresh rate
        else {
            float bestRefreshRate = display.getRefreshRate();
            for (float candidate : display.getSupportedRefreshRates()) {
                LimeLog.info("Examining refresh rate: "+candidate);

                if (candidate > bestRefreshRate) {
                    // Ensure the frame rate stays around 60 Hz for <= 60 FPS streams
                    if (prefConfig.fps <= 60) {
                        if (candidate >= 63) {
                            continue;
                        }
                    }

                    bestRefreshRate = candidate;
                }
            }

            LimeLog.info("Selected refresh rate: "+bestRefreshRate);
            windowLayoutParams.preferredRefreshRate = bestRefreshRate;
            displayRefreshRate = bestRefreshRate;

            // Apply the refresh rate change
            getWindow().setAttributes(windowLayoutParams);
        }

        // Until Marshmallow, we can't ask for a 4K display mode, so we'll
        // need to hint the OS to provide one.
        boolean aspectRatioMatch = false;
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) {
            // We'll calculate whether we need to scale by aspect ratio. If not, we'll use
            // setFixedSize so we can handle 4K properly. The only known devices that have
            // >= 4K screens have exactly 4K screens, so we'll be able to hit this good path
            // on these devices. On Marshmallow, we can start changing to 4K manually but no
            // 4K devices run 6.0 at the moment.
            Point screenSize = new Point(0, 0);
            display.getSize(screenSize);

            double screenAspectRatio = ((double)screenSize.y) / screenSize.x;
            double streamAspectRatio = ((double)prefConfig.height) / prefConfig.width;
            if (Math.abs(screenAspectRatio - streamAspectRatio) < 0.001) {
                LimeLog.info("Stream has compatible aspect ratio with output display");
                aspectRatioMatch = true;
            }
        }

        if (prefConfig.stretchVideo || aspectRatioMatch) {
            // Set the surface to the size of the video
            streamView.getHolder().setFixedSize(prefConfig.width, prefConfig.height);
        }
        else {
            // Set the surface to scale based on the aspect ratio of the stream
            streamView.setDesiredAspectRatio((double)prefConfig.width / (double)prefConfig.height);
        }

        // Set the desired refresh rate that will get passed into setFrameRate() later
        desiredRefreshRate = displayRefreshRate;

        // The current display rate still belongs to the old surface at this point.
        return displayRefreshRate;
    }

    @SuppressLint("InlinedApi")
    private final Runnable hideSystemUi = new Runnable() {
            @Override
            public void run() {
                // TODO: Do we want to use WindowInsetsController here on R+ instead of
                // SYSTEM_UI_FLAG_IMMERSIVE_STICKY? They seem to do the same thing as of S...

                // In multi-window mode on N+, we need to drop our layout flags or we'll
                // be drawing underneath the system UI.
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N && isInMultiWindowMode()) {
                    Game.this.getWindow().getDecorView().setSystemUiVisibility(
                            View.SYSTEM_UI_FLAG_LAYOUT_STABLE);
                }
                else {
                    // Use immersive mode
                    Game.this.getWindow().getDecorView().setSystemUiVisibility(
                            View.SYSTEM_UI_FLAG_LAYOUT_STABLE |
                            View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION |
                            View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN |
                            View.SYSTEM_UI_FLAG_HIDE_NAVIGATION |
                            View.SYSTEM_UI_FLAG_FULLSCREEN |
                            View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY);
                }
            }
    };

    private void hideSystemUi(int delay) {
        Handler h = getWindow().getDecorView().getHandler();
        if (h != null) {
            h.removeCallbacks(hideSystemUi);
            h.postDelayed(hideSystemUi, delay);
        }
    }

    @Override
    @TargetApi(Build.VERSION_CODES.N)
    public void onMultiWindowModeChanged(boolean isInMultiWindowMode) {
        super.onMultiWindowModeChanged(isInMultiWindowMode);

        // In multi-window, we don't want to use the full-screen layout
        // flag. It will cause us to collide with the system UI.
        // This function will also be called for PiP so we can cover
        // that case here too.
        if (isInMultiWindowMode) {
            getWindow().clearFlags(WindowManager.LayoutParams.FLAG_FULLSCREEN);
            if (decoderRenderer != null) {
                decoderRenderer.notifyVideoBackground();
            }
        }
        else {
            getWindow().addFlags(WindowManager.LayoutParams.FLAG_FULLSCREEN);
            if (decoderRenderer != null) {
                decoderRenderer.notifyVideoForeground();
            }
        }

        // Correct the system UI visibility flags
        hideSystemUi(50);
    }

    @Override
    @TargetApi(Build.VERSION_CODES.O)
    public void onPictureInPictureModeChanged(boolean isInPictureInPictureMode,
                                              android.content.res.Configuration newConfig) {
        super.onPictureInPictureModeChanged(isInPictureInPictureMode, newConfig);
        syncPipOverlayState(isInPictureInPictureMode);
        updateInputHints();
        syncGyroMouseState();
        if (isInPictureInPictureMode) {
            pipExited = false;
            stopRemoteMicrophone();
            startBackgroundStreamService();
        } else {
            pipExited = true;
            checkPipDismissed();
            View decor = getWindow() != null ? getWindow().getDecorView() : null;
            if (decor != null) {
                decor.post(this::applyResponsiveStreamOverlayLayout);
            }
        }
    }

    @Override
    protected void onSaveInstanceState(Bundle outState) {
        super.onSaveInstanceState(outState);
        outState.putBoolean(STATE_SUPPRESS_DISCONNECT_ON_TRANSIENT_ACTIVITY, suppressDisconnectOnTransientActivity);
        outState.putBoolean(STATE_IN_STREAM_SETTINGS_OPEN, inStreamSettingsOpen);
        if (pendingPresetImportKind != null) {
            outState.putString(STATE_PENDING_PRESET_IMPORT_KIND, pendingPresetImportKind.name());
        }
        if (pendingPresetExportKind != null) {
            outState.putString(STATE_PENDING_PRESET_EXPORT_KIND, pendingPresetExportKind.name());
        }
        if (pendingPresetExportName != null) {
            outState.putString(STATE_PENDING_PRESET_EXPORT_NAME, pendingPresetExportName);
        }
        if (pendingPresetExportPresetId != null) {
            outState.putString(STATE_PENDING_PRESET_EXPORT_PRESET_ID, pendingPresetExportPresetId);
        }
    }

    private void restorePendingPresetState(Bundle savedInstanceState) {
        if (savedInstanceState == null) return;
        suppressDisconnectOnTransientActivity = savedInstanceState.getBoolean(
                STATE_SUPPRESS_DISCONNECT_ON_TRANSIENT_ACTIVITY, false);
        inStreamSettingsOpen = savedInstanceState.getBoolean(
                STATE_IN_STREAM_SETTINGS_OPEN, false);
        String importKind = savedInstanceState.getString(STATE_PENDING_PRESET_IMPORT_KIND);
        if (importKind != null) {
            try {
                pendingPresetImportKind = VirtualControlPresetStore.Kind.valueOf(importKind);
            } catch (IllegalArgumentException ignored) {
                pendingPresetImportKind = null;
            }
        }
        String exportKind = savedInstanceState.getString(STATE_PENDING_PRESET_EXPORT_KIND);
        if (exportKind != null) {
            try {
                pendingPresetExportKind = VirtualControlPresetStore.Kind.valueOf(exportKind);
            } catch (IllegalArgumentException ignored) {
                pendingPresetExportKind = null;
            }
        }
        pendingPresetExportName = savedInstanceState.getString(STATE_PENDING_PRESET_EXPORT_NAME);
        pendingPresetExportPresetId = savedInstanceState.getString(STATE_PENDING_PRESET_EXPORT_PRESET_ID);
    }

    @Override
    protected void onDestroy() {
        pendingReconnectQuit = null;
        if (reconnectQuitDialog != null) reconnectQuitDialog.dismiss();
        if (layoutPrefs != null) layoutPrefs.unregisterOnSharedPreferenceChangeListener(keyboardLayoutChange);
        if (backgroundSession != null) stopBackgroundStreamService();
        virtualPresetIoGeneration.incrementAndGet();
        stopHudTicker();
        if (hudMode == HUD_MODE_DETAILED) {
            LimeLog.infoEvent("stream.hud.detailed_log_stopped", "stream-hud",
                    "串流结束，停止记录串流详细日志", null, null);
        }
        displaySwitchGeneration++;
        dismissTvReconnect();
        cancelActiveTouches();
        gestureHintHandler.removeCallbacksAndMessages(null);
        if (shortcutRailController != null) shortcutRailController.cancelPendingActions();
        if (streamView != null) streamView.removeCallbacks(panFrame);
        panFrameTime = 0;
        if (inputHints != null) { inputHints.close(); inputHints = null; }
        if (virtualKeyOverlay != null) virtualKeyOverlay.releaseAllInputs();
        if (gyroMouseController != null) gyroMouseController.stop();
        stopRemoteMicrophone();
        com.limelight.piulink.MonitorSelection.cancel(this);
        String remainingPrep = getIntent().getStringExtra(EXTRA_DISPLAY_PREPARATION);
        if (remainingPrep != null) {
            com.limelight.piulink.MonitorSelection.release(this, getIntent().getStringExtra(EXTRA_HOST), remainingPrep);
            getIntent().removeExtra(EXTRA_DISPLAY_PREPARATION);
        }
        autoBitrateHandler.removeCallbacks(autoBitrateStableSample);
        autoBitrateHandler.removeCallbacks(restoreInviteBitrate);
        autoBitrateHandler.removeCallbacks(contentAdaptiveControlRetry);
        reconnectHandler.removeCallbacksAndMessages(null);
        if (inviteRecoveryWorker != null) inviteRecoveryWorker.interrupt();

        if (keyboardLayoutRoot != null && keyboardLayoutListener != null) {
            keyboardLayoutRoot.getViewTreeObserver()
                    .removeOnGlobalLayoutListener(keyboardLayoutListener);
        }
        if (overlayDecorLayoutListener != null && getWindow() != null) {
            getWindow().getDecorView().removeOnLayoutChangeListener(overlayDecorLayoutListener);
            overlayDecorLayoutListener = null;
        }

        if (KeyInterceptorService.instance != null) {
            KeyInterceptorService.instance.updateKeyFiltering(false);
        }

        if (activeInstance == this) {
            activeInstance = null;
            com.limelight.computers.ComputerManagerService.notifyStreamStateChanged();
        }
        unregisterBecomingNoisyReceiver();
        abandonStreamAudioFocus();
        if (!attemptedConnection && conn != null) {
            final NvConnection prelaunched = conn;
            new Thread(() -> prelaunched.stop(true), "PiuLinkPrelaunchCleanup").start();
        }

        super.onDestroy();

        if (controllerHandler != null) {
            controllerHandler.destroy();
        }
        if (keyboardTranslator != null) {
            InputManager inputManager = (InputManager) getSystemService(Context.INPUT_SERVICE);
            inputManager.unregisterInputDeviceListener(keyboardTranslator);
            inputManager.unregisterInputDeviceListener(gamepadDeviceCleanupListener);
        }

        if (lowLatencyWifiLock != null) {
            lowLatencyWifiLock.release();
        }
        if (highPerfWifiLock != null) {
            highPerfWifiLock.release();
        }

        if (connectedToUsbDriverService) {
            // Unbind from the discovery service
            unbindService(usbDriverServiceConnection);
        }

        // Destroy the capture provider
        cursorHandler.removeCallbacksAndMessages(null);
        inputCaptureProvider.destroy();
        if (replacementStreamIntent != null) {
            Intent replacement = replacementStreamIntent;
            android.content.Context appContext = getApplicationContext();
            new Handler(Looper.getMainLooper()).post(() -> appContext.startActivity(replacement));
        }
    }

    @Override
    protected void onResume() {
        super.onResume();

        activityResumed = true;
        backgroundStopped = false;
        boolean returningFromSettings = inStreamSettingsOpen;
        inStreamSettingsOpen = false;
        notificationPermissionPending = false;
        suppressDisconnectOnTransientActivity = false;
        requestStreamAudioFocus();
        if (connected) {
            boolean previousTrackpad = prefConfig.touchscreenTrackpad;
            prefConfig.reloadTouchPreferences(this, currentHostUuid());
            if (previousTrackpad != prefConfig.touchscreenTrackpad) {
                applyTouchMode(prefConfig.touchscreenTrackpad);
            }
            if (returningFromSettings && layoutPrefs != null) {
                keySettings = new com.limelight.piulink.KeyboardCustomization(
                        android.preference.PreferenceManager.getDefaultSharedPreferences(this));
                usePcKeyboard = layoutPrefs.getBoolean(StreamLayout.PC, false);
                bottomShortcutsEnabled = StreamLayout.barEnabled(layoutPrefs);
                bottomShortcutCollapsed = StreamLayout.barCollapsed(layoutPrefs);
                rebuildBottomShortcuts();
                updateBottomShortcuts();
                if (pcKeyboard != null) {
                    if (!usePcKeyboard && pcKeyboardVisible()) {
                        hidePcKeyboard();
                    } else {
                        bindPcKeyboard();
                    }
                }
                applyCursorSize(StreamLayout.CURSOR_SIZE.read(layoutPrefs));
                setPreferredOrientationForCurrentDisplay();
                refreshRightDock();
                applyResponsiveStreamOverlayLayout();
            }
            applyGyroMousePreferences();
            syncGyroMouseState();
            updatePipAutoEnter();
            updateStreamMenuSettingStates();
        }
        updateInputHints();
        startGrantedMicrophone();
        updateMicControls();
        activeInstance = this;
        com.limelight.computers.ComputerManagerService.notifyStreamStateChanged();
        backgroundTransitionRequested = false;
        pipExited = false;
        streamPageStopped = false;
        stopBackgroundStreamService();

        if (prefConfig.keyboardInterceptor && !KeyInterceptorService.isServiceRunning && !keyboardInterceptorWarningShown) {
            keyboardInterceptorWarningShown = true;
            Toast.makeText(this, "键盘拦截已开启，但系统无障碍服务未运行，请在系统无障碍设置中重新开启。", Toast.LENGTH_SHORT).show();
        }

        if (pendingAltSwitchAccessibilityHint) {
            pendingAltSwitchAccessibilityHint = false;
            lastAltShortcutUptimeMs = 0L;
            SharedPreferences defaultPrefs = android.preference.PreferenceManager.getDefaultSharedPreferences(this);
            if (!television
                    && !defaultPrefs.getBoolean(PREF_ALT_SWITCH_ACCESSIBILITY_HINT_SHOWN, false)
                    && !KeyInterceptorService.isServiceRunning) {
                showAltSwitchAccessibilityHintDialog(defaultPrefs);
            }
        }

        // Enable key filtering when stream begins
        if (prefConfig.keyboardInterceptor && KeyInterceptorService.instance != null) {
            syncKeyboardOwner();
        }
    }

    private void noteAltShortcutKeyIfNeeded(int keyCode, KeyEvent event) {
        if (television || event == null || prefConfig == null) return;
        if (prefConfig.keyboardInterceptor && KeyInterceptorService.isServiceRunning) return;
        if (keyCode == KeyEvent.KEYCODE_ALT_LEFT
                || keyCode == KeyEvent.KEYCODE_ALT_RIGHT
                || event.isAltPressed()) {
            lastAltShortcutUptimeMs = SystemClock.uptimeMillis();
        }
    }

    private void maybeArmAltSwitchAccessibilityHint() {
        if (television || leavingStream || isFinishing() || prefConfig == null) return;
        if (prefConfig.keyboardInterceptor && KeyInterceptorService.isServiceRunning) return;
        if (lastAltShortcutUptimeMs > 0L
                && (SystemClock.uptimeMillis() - lastAltShortcutUptimeMs) <= ALT_SWITCH_WINDOW_MS) {
            pendingAltSwitchAccessibilityHint = true;
        }
    }

    private void showAltSwitchAccessibilityHintDialog(SharedPreferences defaultPrefs) {
        defaultPrefs.edit().putBoolean(PREF_ALT_SWITCH_ACCESSIBILITY_HINT_SHOWN, true).apply();
        new com.limelight.utils.TouchDialog(this)
                .setTitle(R.string.alt_switch_accessibility_title)
                .setMessage(R.string.alt_switch_accessibility_message)
                .setPositiveButton(R.string.accessibility_btn_open_settings, (d, w) -> {
                    defaultPrefs.edit().putBoolean("checkbox_keyboard_interceptor", true).apply();
                    if (prefConfig != null) {
                        prefConfig.keyboardInterceptor = true;
                    }
                    try {
                        startActivity(new Intent(android.provider.Settings.ACTION_ACCESSIBILITY_SETTINGS));
                    } catch (Exception e) {
                        Toast.makeText(this, R.string.accessibility_settings_unavailable,
                                Toast.LENGTH_SHORT).show();
                    }
                })
                .setNeutralButton(R.string.accessibility_btn_open_app_info, (d, w) -> {
                    try {
                        Intent intent = new Intent(android.provider.Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                                android.net.Uri.fromParts("package", getPackageName(), null));
                        startActivity(intent);
                    } catch (Exception e) {
                        Toast.makeText(this, R.string.accessibility_settings_unavailable,
                                Toast.LENGTH_SHORT).show();
                    }
                })
                .setNegativeButton(R.string.accessibility_btn_got_it, null)
                .show();
    }

    @Override
    protected void onPause() {
        maybeArmAltSwitchAccessibilityHint();
        activityResumed = false;
        hidePcKeyboard();
        updateInputHints();
        if (remoteMic != null) stopRemoteMicrophone();
        else updateMicControls();
        releaseForwardedKeys();
        if (virtualKeyOverlay != null) virtualKeyOverlay.releaseAllInputs();
        if (gyroMouseController != null) gyroMouseController.stop();
        syncKeyboardOwner();
        if (streamView != null) streamView.invalidateInputSession();
        if (isFinishing()) {
            if (activeInstance == this) {
                activeInstance = null;
                com.limelight.computers.ComputerManagerService.notifyStreamStateChanged();
            }

            // Stop any further input device notifications before we lose focus (and pointer capture)
            if (controllerHandler != null) {
                controllerHandler.stop();
            }

            // Ungrab input to prevent further input device notifications
            setInputGrabState(false);
        }

        super.onPause();
    }

    @Override
    protected void onStop() {
        backgroundStopped = true;
        stopRemoteMicrophone();
        if (suppressDisconnectOnTransientActivity && !leavingStream && !isFinishing()) {
            // Keep the active stream alive while a transient system document picker is open.
            super.onStop();
            return;
        }
        if (backgroundSession != null && !leavingStream && !isFinishing() && !pipExited) {
            checkPipDismissed();
            // Background streaming is active; keep BackgroundStreamService and the remote
            // session alive until the user disconnects or returns to foreground.
            super.onStop();
            return;
        }
        boolean dismissedFromPip = pipExited && backgroundSession != null && !leavingStream;
        pipExited = false;
        displaySwitchGeneration++;
        detachStreamDisplayControls();
        com.limelight.piulink.MonitorSelection.cancel(this);
        com.limelight.piulink.MonitorSelection.release(this, getIntent().getStringExtra(EXTRA_HOST),
                getIntent().getStringExtra(EXTRA_DISPLAY_PREPARATION));
        getIntent().removeExtra(EXTRA_DISPLAY_PREPARATION);
        if (backgroundSession != null) stopBackgroundStreamService();
        if (dismissedFromPip) {
            leavingStream = true;
            displayedFailureDialog = true;
            reconnectHandler.removeCallbacksAndMessages(null);
            setInputGrabState(false);
            if (connecting || connected) {
                stopConnection(null, !television);
            }
            super.onStop();
            finish();
            return;
        }
        streamPageStopped = true;
        displaySwitchGeneration++;
        dismissTvReconnect();
        displayedFailureDialog = true;
        reconnectHandler.removeCallbacksAndMessages(null);
        if (inviteRecoveryWorker != null) {
            inviteRecoveryWorker.interrupt();
            inviteRecoveryWorker = null;
        }
        autoBitrateHandler.removeCallbacks(autoBitrateStableSample);

        if (KeyInterceptorService.instance != null) {
            KeyInterceptorService.instance.updateKeyFiltering(false);
        }

        super.onStop();

        SpinnerDialog.closeDialogs(this);
        Dialog.closeDialogs(this);

        if (virtualController != null) {
            virtualController.hide();
        }
        if (virtualKeyOverlay != null) {
            virtualKeyOverlay.releaseAllInputs();
        }

        if (conn != null) {
            int videoFormat = decoderRenderer.getActiveVideoFormat();

            displayedFailureDialog = true;
            stopConnection(null, !television);

            if (prefConfig.enableLatencyToast) {
                int averageEndToEndLat = decoderRenderer.getAverageEndToEndLatency();
                int averageDecoderLat = decoderRenderer.getAverageDecoderLatency();
                String message = null;
                if (averageEndToEndLat > 0) {
                    message = getResources().getString(R.string.conn_client_latency)+" "+averageEndToEndLat+" ms";
                    if (averageDecoderLat > 0) {
                        message += " ("+getResources().getString(R.string.conn_client_latency_hw)+" "+averageDecoderLat+" ms)";
                    }
                }
                else if (averageDecoderLat > 0) {
                    message = getResources().getString(R.string.conn_hardware_latency)+" "+averageDecoderLat+" ms";
                }

                // Add the video codec to the post-stream toast
                if (message != null) {
                    message += " [";

                    if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H264) != 0) {
                        message += "H.264";
                    }
                    else if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H265) != 0) {
                        message += "HEVC";
                    }
                    else if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_AV1) != 0) {
                        message += "AV1";
                    }
                    else {
                        message += "UNKNOWN";
                    }

                    if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_10BIT) != 0) {
                        message += " HDR";
                    }

                    message += "]";
                }

                if (message != null) {
                    Toast.makeText(this, message, Toast.LENGTH_LONG).show();
                }
            }

            // Clear the tombstone count if we terminated normally
            if (!reportedCrash && tombstonePrefs.getInt("CrashCount", 0) != 0) {
                tombstonePrefs.edit()
                        .putInt("CrashCount", 0)
                        .putInt("LastNotifiedCrashCount", 0)
                        .apply();
            }
        }

        finish();
    }

    private void setInputGrabState(boolean grab) {
        mouseInputStats.reset();
        touchInputStats.reset();
        relativeMouseMotion.reset();
        externalTrackpadScroll.reset();
        if (!grab) {
            releaseForwardedKeys();
            releaseActiveShortcutRailChord();
        }

        // Grab/ungrab the mouse cursor
        if (grab) {
            enableStreamInputCapture();

            // Enabling capture may hide the cursor again, so
            // we will need to show it again.
            if (cursorVisible) {
                inputCaptureProvider.showCursor();
            }
        }
        else {
            inputCaptureProvider.disableCapture();
        }

        // Grab/ungrab system keyboard shortcuts
        setMetaKeyCaptureState(grab);

        grabbedInput = grab;
        syncKeyboardOwner();
    }

    private final Runnable toggleGrab = new Runnable() {
        @Override
        public void run() {
            setInputGrabState(!grabbedInput);
        }
    };

    // Returns true if the key stroke was consumed
    private boolean handleSpecialKeys(int androidKeyCode, boolean down) {
        int modifierMask = 0;
        int nonModifierKeyCode = KeyEvent.KEYCODE_UNKNOWN;

        if (androidKeyCode == KeyEvent.KEYCODE_CTRL_LEFT ||
            androidKeyCode == KeyEvent.KEYCODE_CTRL_RIGHT) {
            modifierMask = KeyboardPacket.MODIFIER_CTRL;
        }
        else if (androidKeyCode == KeyEvent.KEYCODE_SHIFT_LEFT ||
                 androidKeyCode == KeyEvent.KEYCODE_SHIFT_RIGHT) {
            modifierMask = KeyboardPacket.MODIFIER_SHIFT;
        }
        else if (androidKeyCode == KeyEvent.KEYCODE_ALT_LEFT ||
                 androidKeyCode == KeyEvent.KEYCODE_ALT_RIGHT) {
            modifierMask = KeyboardPacket.MODIFIER_ALT;
        }
        else if (androidKeyCode == KeyEvent.KEYCODE_META_LEFT ||
                androidKeyCode == KeyEvent.KEYCODE_META_RIGHT) {
            modifierMask = KeyboardPacket.MODIFIER_META;
        }
        else {
            nonModifierKeyCode = androidKeyCode;
        }

        if (down) {
            this.modifierFlags |= modifierMask;
        }
        else {
            this.modifierFlags &= ~modifierMask;
        }

        // Handle the special combos on the key up
        if (waitingForAllModifiersUp || specialKeyCode != KeyEvent.KEYCODE_UNKNOWN) {
            if (specialKeyCode == androidKeyCode) {
                // If this is a key up for the special key itself, eat that because the host never saw the original key down
                return true;
            }
            else if (modifierFlags != 0) {
                // While we're waiting for modifiers to come up, eat all key downs and allow all key ups to pass
                return down;
            }
            else {
                // When all modifiers are up, perform the special action
                switch (specialKeyCode) {
                    // Toggle input grab
                    case KeyEvent.KEYCODE_Z:
                        Handler h = getWindow().getDecorView().getHandler();
                        if (h != null) {
                            h.postDelayed(toggleGrab, 250);
                        }
                        break;

                    // Quit
                    case KeyEvent.KEYCODE_Q:
                        finish();
                        break;

                    case KeyEvent.KEYCODE_M:
                        runOnUiThread(() -> quickSwitchCapture(0, 0));
                        break;

                    // Toggle cursor visibility
                    case KeyEvent.KEYCODE_C:
                        if (!grabbedInput) {
                            enableStreamInputCapture();
                            grabbedInput = true;
                        }
                        cursorVisible = !cursorVisible;
                        if (cursorVisible) {
                            inputCaptureProvider.showCursor();
                        } else {
                            inputCaptureProvider.hideCursor();
                        }
                        break;

                    default:
                        break;
                }

                // Reset special key state
                specialKeyCode = KeyEvent.KEYCODE_UNKNOWN;
                waitingForAllModifiersUp = false;
            }
        }
        // Check if Ctrl+Alt+Shift is down when a non-modifier key is pressed
        else if ((modifierFlags & (KeyboardPacket.MODIFIER_CTRL | KeyboardPacket.MODIFIER_ALT | KeyboardPacket.MODIFIER_SHIFT)) ==
                (KeyboardPacket.MODIFIER_CTRL | KeyboardPacket.MODIFIER_ALT | KeyboardPacket.MODIFIER_SHIFT) &&
                (down && nonModifierKeyCode != KeyEvent.KEYCODE_UNKNOWN)) {
            switch (androidKeyCode) {
                case KeyEvent.KEYCODE_Z:
                case KeyEvent.KEYCODE_Q:
                case KeyEvent.KEYCODE_C:
                case KeyEvent.KEYCODE_M:
                    // Remember that a special key combo was activated, so we can consume all key
                    // events until the modifiers come up
                    specialKeyCode = androidKeyCode;
                    waitingForAllModifiersUp = true;
                    return true;

                default:
                    // This isn't a special combo that we consume on the client side
                    return false;
            }
        }

        // Not a special combo
        return false;
    }

    // We cannot simply use modifierFlags for all key event processing, because
    // some IMEs will not generate real key events for pressing Shift. Instead
    // they will simply send key events with isShiftPressed() returning true,
    // and we will need to send the modifier flag ourselves.
    private byte getModifierState(KeyEvent event) {
        // Start with the global modifier state to ensure we cover the case
        // detailed in https://github.com/moonlight-stream/moonlight-android/issues/840
        byte modifiers = keyOwners.modifiers();
        int meta = event.getMetaState();
        if (event.isCtrlPressed()) modifiers |= mappedMeta(meta, KeyEvent.KEYCODE_CTRL_LEFT, KeyEvent.KEYCODE_CTRL_RIGHT, KeyEvent.META_CTRL_LEFT_ON, KeyEvent.META_CTRL_RIGHT_ON);
        if (event.isShiftPressed()) modifiers |= mappedMeta(meta, KeyEvent.KEYCODE_SHIFT_LEFT, KeyEvent.KEYCODE_SHIFT_RIGHT, KeyEvent.META_SHIFT_LEFT_ON, KeyEvent.META_SHIFT_RIGHT_ON);
        if (event.isAltPressed()) modifiers |= mappedMeta(meta, KeyEvent.KEYCODE_ALT_LEFT, KeyEvent.KEYCODE_ALT_RIGHT, KeyEvent.META_ALT_LEFT_ON, KeyEvent.META_ALT_RIGHT_ON);
        if (event.isMetaPressed()) modifiers |= mappedMeta(meta, KeyEvent.KEYCODE_META_LEFT, KeyEvent.KEYCODE_META_RIGHT, KeyEvent.META_META_LEFT_ON, KeyEvent.META_META_RIGHT_ON);
        return modifiers;
    }

    private byte mappedMeta(int meta, int left, int right, int leftMask, int rightMask) {
        byte mask = 0;
        if ((meta & leftMask) != 0 || (meta & (leftMask | rightMask)) == 0)
            mask |= com.limelight.piulink.KeyboardCustomization.modifier(keySettings.target(left));
        if ((meta & rightMask) != 0)
            mask |= com.limelight.piulink.KeyboardCustomization.modifier(keySettings.target(right));
        return mask;
    }

    synchronized void sendOwnedKey(int device, int source, int target, short wire, boolean down, byte flags, KeyEvent event) {
        if (device != BOTTOM_KEYS) {
            flushPendingTouchChordRelease();
        }
        if (device != RAIL_KEYS && shortcutRailController != null) {
            shortcutRailController.flushPendingRightDockChordRelease();
        }
        byte mod = com.limelight.piulink.KeyboardCustomization.modifier(target);
        boolean send = down ? keyOwners.press(device, source, wire, mod) : keyOwners.release(device, source, wire);
        if (send) sendTrackedKeyboardInput(wire, down ? KeyboardPacket.KEY_DOWN : KeyboardPacket.KEY_UP,
                event == null ? keyOwners.modifiers() : getModifierState(event), flags);
    }

    public boolean isSessionActive() {
        return connected && conn != null && grabbedInput && activityResumed && hasWindowFocus()
                && !streamMenuOpen && !shortcutRailOpen && !leavingStream
                && !(inPictureInPicture());
    }

    private final com.limelight.piulink.RemoteKeyboardState forwardedKeys = new com.limelight.piulink.RemoteKeyboardState();

    private synchronized void sendTrackedKeyboardInput(short key, byte direction, byte modifiers, byte flags) {
        if (conn == null || !connected) return;
        if (!forwardedKeys.accept(key, direction == KeyboardPacket.KEY_DOWN, flags)) return;
        conn.sendKeyboardInput(key, direction, modifiers, flags);
    }

    synchronized void releaseForwardedKeys() {
        cancelPendingTouchChordRelease();
        java.util.Map<Short, Byte> releases = forwardedKeys.releaseAll();
        if (conn != null && connected) {
            for (java.util.Map.Entry<Short, Byte> key : releases.entrySet())
                conn.sendKeyboardInput(key.getKey(), KeyboardPacket.KEY_UP, (byte) 0, key.getValue());
        }
        keyOwners.clear();
        modifierFlags = 0;
    }

    void syncKeyboardOwner() {
        if (streamView != null && streamView.needsInputRestart() && isSessionActive()) {
            streamView.post(() -> {
                if (!isSessionActive() || !streamView.needsInputRestart() || pcKeyboardVisible()) return;
                streamView.requestFocus();
                ((InputMethodManager) getSystemService(INPUT_METHOD_SERVICE)).restartInput(streamView);
            });
        }
        if (KeyInterceptorService.instance != null)
            KeyInterceptorService.instance.updateKeyFiltering(prefConfig != null &&
                    prefConfig.keyboardInterceptor && isSessionActive());
    }

    private boolean canSendRemoteText() {
        return !streamMenuOpen && streamInputAvailable();
    }

    private void sendClipboardTextToHost() {
        android.content.ClipboardManager clipboard =
                (android.content.ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
        if (clipboard == null || !clipboard.hasPrimaryClip()) {
            Toast.makeText(this, R.string.stream_clipboard_empty, Toast.LENGTH_SHORT).show();
            return;
        }
        android.content.ClipData clip = clipboard.getPrimaryClip();
        if (clip == null || clip.getItemCount() == 0) {
            Toast.makeText(this, R.string.stream_clipboard_empty, Toast.LENGTH_SHORT).show();
            return;
        }
        CharSequence raw = clip.getItemAt(0).coerceToText(this);
        String text = raw == null ? "" : raw.toString();
        if (text.isEmpty()) {
            Toast.makeText(this, R.string.stream_clipboard_empty, Toast.LENGTH_SHORT).show();
            return;
        }
        if (conn == null || !connected) {
            return;
        }
        conn.sendUtf8Text(text);
        Toast.makeText(this, R.string.stream_clipboard_sent, Toast.LENGTH_SHORT).show();
    }

    private boolean streamInputAvailable() {
        return conn != null && connected && activityResumed && hasWindowFocus()
                && !shortcutRailOpen && !leavingStream
                && !(inPictureInPicture());
    }

    public boolean handleAccessibilityKeyEvent(KeyEvent event) {
        if (!isSessionActive()) return false;
        if (handleTvMenuKey(event)) return true;
        if (event.getAction() == KeyEvent.ACTION_DOWN) {
            return handleKeyDown(event);
        } else if (event.getAction() == KeyEvent.ACTION_UP) {
            return handleKeyUp(event);
        }
        return false;
    }

    boolean trackVirtualKey(short keyWithPrefix, boolean down) {
        int vk = keyWithPrefix & 0xff;
        byte bit = switch (vk) {
            case 0x10, 0xA0, 0xA1 -> KeyboardPacket.MODIFIER_SHIFT;
            case 0x11, 0xA2, 0xA3 -> KeyboardPacket.MODIFIER_CTRL;
            case 0x12, 0xA4, 0xA5 -> KeyboardPacket.MODIFIER_ALT;
            case 0x5B, 0x5C -> KeyboardPacket.MODIFIER_META;
            default -> 0;
        };
        return down
                ? keyOwners.press(VIRTUAL_KEYS, vk, keyWithPrefix, bit)
                : keyOwners.release(VIRTUAL_KEYS, vk, keyWithPrefix);
    }

    static boolean isStreamGamepadEvent(KeyEvent event) {
        return (event.isFromSource(InputDevice.SOURCE_GAMEPAD) || event.isFromSource(InputDevice.SOURCE_JOYSTICK)
                    || (event.isFromSource(InputDevice.SOURCE_DPAD) && event.getDevice() != null
                        && (event.getDevice().supportsSource(InputDevice.SOURCE_GAMEPAD)
                            || event.getDevice().supportsSource(InputDevice.SOURCE_JOYSTICK))))
                && ControllerHandler.isGameControllerDevice(event.getDevice());
    }

    private boolean isExternalHardwareKeyboardEvent(KeyEvent event) {
        if (event == null) {
            return false;
        }
        if ((event.getFlags() & (KeyEvent.FLAG_VIRTUAL_HARD_KEY | KeyEvent.FLAG_SOFT_KEYBOARD)) != 0) {
            return false;
        }
        int src = event.getSource();
        if ((src & InputDevice.SOURCE_MOUSE) == InputDevice.SOURCE_MOUSE ||
                (src & InputDevice.SOURCE_MOUSE_RELATIVE) == InputDevice.SOURCE_MOUSE_RELATIVE) {
            return false;
        }
        if (ControllerHandler.isGameControllerDevice(event.getDevice())) {
            return false;
        }
        return (src & InputDevice.SOURCE_KEYBOARD) == InputDevice.SOURCE_KEYBOARD
                && event.getDeviceId() != KeyCharacterMap.VIRTUAL_KEYBOARD;
    }

    private boolean handleExternalKeyboardEscPassThrough(KeyEvent event) {
        if (television || streamMenuOpen || shortcutRailOpen || leavingStream) {
            return false;
        }
        if (prefConfig == null || !prefConfig.externalKeyboardEscPassThrough) {
            return false;
        }
        int keyCode = event.getKeyCode();
        if (keyCode != KeyEvent.KEYCODE_ESCAPE && keyCode != KeyEvent.KEYCODE_BACK) {
            return false;
        }
        if (keyCode == KeyEvent.KEYCODE_BACK && !isExternalHardwareKeyboardEvent(event)) {
            return false;
        }
        if (keyCode == KeyEvent.KEYCODE_ESCAPE &&
                ((event.getFlags() & KeyEvent.FLAG_VIRTUAL_HARD_KEY) != 0 ||
                        ControllerHandler.isGameControllerDevice(event.getDevice()))) {
            return false;
        }
        int action = event.getAction();
        if (action == KeyEvent.ACTION_DOWN) {
            if (event.getRepeatCount() == 0 && conn != null) {
                short translated = keyboardTranslator.translate(KeyEvent.KEYCODE_ESCAPE, -1);
                if (translated != 0) {
                    sendOwnedKey(event.getDeviceId(), keyCode, KeyEvent.KEYCODE_ESCAPE,
                            translated, true, (byte) 0, event);
                }
            }
            return true;
        } else if (action == KeyEvent.ACTION_UP) {
            if (conn != null) {
                short translated = keyboardTranslator.translate(KeyEvent.KEYCODE_ESCAPE, -1);
                if (translated != 0) {
                    sendOwnedKey(event.getDeviceId(), keyCode, KeyEvent.KEYCODE_ESCAPE,
                            translated, false, (byte) 0, event);
                }
            }
            return true;
        }
        return false;
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        int keyCode = event.getKeyCode();
        noteAltShortcutKeyIfNeeded(keyCode, event);
        if (handleTvMenuKey(event)) return true;
        if (television && dispatchTvStreamKey(event)) return true;
        // Some Android TV controller mappings expose the physical east button by its Linux
        // scan code but rewrite or omit KEYCODE_BUTTON_B. Accept both representations.
        boolean gamepadBack = television ? TvStreamKeys.east(keyCode, event.getScanCode(), inputSources(event))
                : keyCode == KeyEvent.KEYCODE_BUTTON_B || event.getScanCode() == 305;
        if (gamepadBack) {
            LimeLog.info("Stream Activity received gamepad Back/B: key=" + keyCode +
                    " scan=" + event.getScanCode() + " action=" + event.getAction() +
                    " device=" + event.getDeviceId() + " source=" + event.getSource() +
                    " menuOpen=" + streamMenuOpen + " railOpen=" + shortcutRailOpen +
                    " leaving=" + leavingStream);
        }
        if (!television && keyCode == KeyEvent.KEYCODE_BACK &&
                SystemClock.uptimeMillis() < suppressOverlayFallbackUntilMs) {
            return true;
        }
        if (!television && keyCode == KeyEvent.KEYCODE_DPAD_CENTER &&
                SystemClock.uptimeMillis() < suppressOverlayFallbackUntilMs) {
            return true;
        }
        if (keyCode == KeyEvent.KEYCODE_DPAD_LEFT ||
                keyCode == KeyEvent.KEYCODE_DPAD_RIGHT) {
            LimeLog.info("Stream Activity received DPAD: key=" + keyCode +
                    " action=" + event.getAction() + " device=" + event.getDeviceId() +
                    " source=" + event.getSource() + " railOpen=" + shortcutRailOpen);
        }

        if (virtualControlsPresetManager != null && virtualControlsPresetManager.isShowing()) {
            if (keyCode == KeyEvent.KEYCODE_BACK || keyCode == KeyEvent.KEYCODE_ESCAPE || gamepadBack) {
                if (event.getAction() == KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0) {
                    if (gamepadBack) {
                        suppressOverlayFallbackUntilMs = SystemClock.uptimeMillis() + 750;
                    }
                    virtualControlsPresetManager.dismiss();
                }
                return true;
            }
            return super.dispatchKeyEvent(event);
        }

        if ((streamMenuOpen || shortcutRailOpen) &&
                (keyCode == KeyEvent.KEYCODE_DPAD_UP ||
                        keyCode == KeyEvent.KEYCODE_DPAD_DOWN)) {
            if (event.getAction() == KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0) {
                moveOverlayFocus(keyCode == KeyEvent.KEYCODE_DPAD_DOWN ? 1 : -1);
            }
            return true;
        }

        if ((streamMenuOpen || shortcutRailOpen) &&
                (keyCode == KeyEvent.KEYCODE_BUTTON_A ||
                        keyCode == KeyEvent.KEYCODE_DPAD_CENTER ||
                        keyCode == KeyEvent.KEYCODE_ENTER ||
                        keyCode == KeyEvent.KEYCODE_NUMPAD_ENTER)) {
            if (event.getAction() == KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0) {
                View focused = getCurrentFocus();
                if (focused != null) {
                    focused.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY);
                    focused.performClick();
                    LimeLog.info("Activated overlay focus with key=" + keyCode);
                }
                if (keyCode == KeyEvent.KEYCODE_BUTTON_A) {
                    suppressOverlayFallbackUntilMs = SystemClock.uptimeMillis() + 750;
                }
            }
            return true;
        }

        if (streamMenuOpen &&
                (keyCode == KeyEvent.KEYCODE_DPAD_LEFT || keyCode == KeyEvent.KEYCODE_DPAD_RIGHT)) {
            if (event.getAction() == KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0) {
                moveStreamMenuHorizontal(keyCode == KeyEvent.KEYCODE_DPAD_RIGHT ? 1 : -1);
            }
            return true;
        }

        if (streamMenuOpen && (keyCode == KeyEvent.KEYCODE_BACK || keyCode == KeyEvent.KEYCODE_ESCAPE || gamepadBack)) {
            if (event.getAction() == KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0) {
                if (gamepadBack) {
                    suppressOverlayFallbackUntilMs = SystemClock.uptimeMillis() + 750;
                }
                setStreamMenuOpen(false, true);
                streamView.requestFocus();
                LimeLog.info("Closed stream menu panel with key=" + keyCode);
            }
            return true;
        }

        if (shortcutRailOpen && (keyCode == KeyEvent.KEYCODE_DPAD_LEFT ||
                keyCode == KeyEvent.KEYCODE_BACK || keyCode == KeyEvent.KEYCODE_ESCAPE || gamepadBack)) {
            if (event.getAction() == KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0) {
                if (gamepadBack) {
                    suppressOverlayFallbackUntilMs = SystemClock.uptimeMillis() + 750;
                }
                releaseActiveShortcutRailChord();
                setShortcutRailOpen(false, true);
                streamView.requestFocus();
                LimeLog.info("Closed shortcut rail with key=" + keyCode);
            }
            return true;
        }

        if (handleExternalKeyboardEscPassThrough(event)) {
            return true;
        }
        if (!television && !leavingStream && !streamMenuOpen && !shortcutRailOpen
                && keyCode == KeyEvent.KEYCODE_ESCAPE && prefConfig != null
                && !prefConfig.externalKeyboardEscPassThrough && isExternalHardwareKeyboardEvent(event)) {
            if (event.getAction() == KeyEvent.ACTION_UP && !event.isCanceled()) onBackPressed();
            return true;
        }

        // Focus is not guaranteed to remain on StreamView on Android TV (SurfaceView and
        // vendor input-method implementations frequently move it). Reserve left/right at
        // the Activity boundary for TV remotes only. A gamepad D-pad belongs to the streamed
        // game and must never open an edge overlay.
        if (!shortcutRailOpen && !streamMenuOpen &&
                handleStreamOverlayNavigation(keyCode, event)) {
            return true;
        }

        // Route hardware gamepad button/D-pad events directly to ControllerHandler during
        // active gameplay so focus drifting onto an overlay/dock button never swallows them.
        if (!streamMenuOpen && !shortcutRailOpen && !leavingStream && !pcKeyboardVisible()
                && canSendRemoteText()
                && isStreamGamepadEvent(event)) {
            int action = event.getAction();
            if (action == KeyEvent.ACTION_DOWN && handleKeyDown(event)) {
                return true;
            }
            if (action == KeyEvent.ACTION_UP && handleKeyUp(event)) {
                return true;
            }
        }
        return super.dispatchKeyEvent(event);
    }

    @Override
    public boolean onKeyDown(int keyCode, KeyEvent event) {
        // A consumed accessibility event never reaches this callback. Events delivered here
        // belong to the Activity, including when filtering was refused or disconnected.
        noteAltShortcutKeyIfNeeded(keyCode, event);
        return handleKeyDown(event) || super.onKeyDown(keyCode, event);
    }

    @Override
    public boolean handleKeyDown(KeyEvent event) {
        if (!canSendRemoteText()) return false;
        // Pass-through virtual navigation keys
        if ((event.getFlags() & KeyEvent.FLAG_VIRTUAL_HARD_KEY) != 0) {
            return false;
        }

        // Handle a synthetic back button event that some Android OS versions
        // create as a result of a right-click. This event WILL repeat if
        // the right mouse button is held down, so we ignore those.
        int eventSource = event.getSource();
        if ((eventSource == InputDevice.SOURCE_MOUSE ||
                eventSource == InputDevice.SOURCE_MOUSE_RELATIVE) &&
                event.getKeyCode() == KeyEvent.KEYCODE_BACK) {

            // Send the right mouse button event if mouse back and forward
            // are disabled. If they are enabled, handleMotionEvent() will take
            // care of this.
            if (!prefConfig.mouseNavButtons && conn != null) {
                conn.sendMouseButtonDown(MouseButtonPacket.BUTTON_RIGHT);
            }

            // Always return true, otherwise the back press will be propagated
            // up to the parent and finish the activity.
            return true;
        }

        boolean handled = false;

        if (ControllerHandler.isGameControllerDevice(event.getDevice())) {
            // Always try the controller handler first, unless it's an alphanumeric keyboard device.
            // Otherwise, controller handler will eat keyboard d-pad events.
            handled = controllerHandler.handleButtonDown(event);
        }

        // Try the keyboard handler if it wasn't handled as a game controller
        if (!handled) {
            // Let this method take duplicate key down events
            if (handleSpecialKeys(event.getKeyCode(), true)) {
                return true;
            }

            // Pass through keyboard input if we're not grabbing
            if (!grabbedInput) {
                return false;
            }

            // We'll send it as a raw key event if we have a key mapping, otherwise we'll send it
            // as UTF-8 text (if it's a printable character).
            int source = event.getKeyCode();
            int target = keySettings.target(source);
            int layoutDevice = target == source ? event.getDeviceId() : -1;
            short translated = keyboardTranslator.translate(target, layoutDevice);
            byte flags = target != source || keyboardTranslator.hasNormalizedMapping(source, layoutDevice) ? 0 : MoonBridge.SS_KBE_FLAG_NON_NORMALIZED;
            if (translated == 0) {
                // Make sure it has a valid Unicode representation and it's not a dead character
                // (which we don't support). If those are true, we can send it as UTF-8 text.
                //
                // NB: We need to be sure this happens before the getRepeatCount() check because
                // UTF-8 events don't auto-repeat on the host side.
                int unicodeChar = event.getUnicodeChar();
                if ((unicodeChar & KeyCharacterMap.COMBINING_ACCENT) == 0 && (unicodeChar & KeyCharacterMap.COMBINING_ACCENT_MASK) != 0) {
                    if (conn != null) {
                        if (canSendRemoteText() && Character.isValidCodePoint(unicodeChar))
                            conn.sendUtf8Text(new String(Character.toChars(unicodeChar)));
                    }
                    return true;
                }

                return false;
            }

            // Android generates repeated ACTION_DOWN events while a hardware key is held.
            // The host handles normal repeats itself, but Alt+Tab is special: repeating Tab
            // while Alt remains down is what advances the Windows task switcher.
            if (event.getRepeatCount() > 0) {
                flushPendingTouchChordRelease();
                if (shortcutRailController != null) {
                    shortcutRailController.flushPendingRightDockChordRelease();
                }
                byte modifiers = getModifierState(event);
                if (target == KeyEvent.KEYCODE_TAB &&
                        (modifiers & KeyboardPacket.MODIFIER_ALT) != 0 &&
                        conn != null) {
                    sendTrackedKeyboardInput(translated, KeyboardPacket.KEY_UP, modifiers,
                            flags);
                    sendTrackedKeyboardInput(translated, KeyboardPacket.KEY_DOWN, modifiers,
                            flags);
                }
                return true;
            }

            if (conn != null) {
                sendOwnedKey(event.getDeviceId(), source, target, translated, true, flags, event);
            }
        }

        return true;
    }

    @Override
    public boolean onKeyUp(int keyCode, KeyEvent event) {
        // See onKeyDown: never infer ownership from service process liveness.
        return handleKeyUp(event) || super.onKeyUp(keyCode, event);
    }

    @Override
    public boolean handleKeyUp(KeyEvent event) {
        if (!canSendRemoteText()) return false;
        // Pass-through virtual navigation keys
        if ((event.getFlags() & KeyEvent.FLAG_VIRTUAL_HARD_KEY) != 0) {
            return false;
        }

        // Handle a synthetic back button event that some Android OS versions
        // create as a result of a right-click.
        int eventSource = event.getSource();
        if ((eventSource == InputDevice.SOURCE_MOUSE ||
                eventSource == InputDevice.SOURCE_MOUSE_RELATIVE) &&
                event.getKeyCode() == KeyEvent.KEYCODE_BACK) {

            // Send the right mouse button event if mouse back and forward
            // are disabled. If they are enabled, handleMotionEvent() will take
            // care of this.
            if (!prefConfig.mouseNavButtons) {
                conn.sendMouseButtonUp(MouseButtonPacket.BUTTON_RIGHT);
            }

            // Always return true, otherwise the back press will be propagated
            // up to the parent and finish the activity.
            return true;
        }

        boolean handled = false;
        if (ControllerHandler.isGameControllerDevice(event.getDevice())) {
            // Always try the controller handler first, unless it's an alphanumeric keyboard device.
            // Otherwise, controller handler will eat keyboard d-pad events.
            handled = controllerHandler.handleButtonUp(event);
        }

        // Try the keyboard handler if it wasn't handled as a game controller
        if (!handled) {
            if (handleSpecialKeys(event.getKeyCode(), false)) {
                return true;
            }

            // Pass through keyboard input if we're not grabbing
            if (!grabbedInput) {
                return false;
            }

            int source = event.getKeyCode();
            int target = keySettings.target(source);
            int layoutDevice = target == source ? event.getDeviceId() : -1;
            short translated = keyboardTranslator.translate(target, layoutDevice);
            byte flags = target != source || keyboardTranslator.hasNormalizedMapping(source, layoutDevice) ? 0 : MoonBridge.SS_KBE_FLAG_NON_NORMALIZED;
            if (translated == 0) {
                // If we sent this event as UTF-8 on key down, also report that it was handled
                // when we get the key up event for it.
                int unicodeChar = event.getUnicodeChar();
                return (unicodeChar & KeyCharacterMap.COMBINING_ACCENT) == 0 && (unicodeChar & KeyCharacterMap.COMBINING_ACCENT_MASK) != 0;
            }

            if (conn != null) {
                sendOwnedKey(event.getDeviceId(), source, target, translated, false, flags, event);
            }
        }

        return true;
    }

    @Override
    public boolean onKeyMultiple(int keyCode, int repeatCount, KeyEvent event) {
        return handleKeyMultiple(event) || super.onKeyMultiple(keyCode, repeatCount, event);
    }

    private boolean handleKeyMultiple(KeyEvent event) {
        if (!canSendRemoteText()) return false;
        // We can receive keys from a software keyboard that don't correspond to any existing
        // KEYCODE value. Android will give those to us as an ACTION_MULTIPLE KeyEvent.
        //
        // Despite the fact that the Android docs say this is unused since API level 29, these
        // events are still sent as of Android 13 for the above case.
        //
        // For other cases of ACTION_MULTIPLE, we will not report those as handled so hopefully
        // they will be passed to us again as regular singular key events.
        if (event.getKeyCode() != KeyEvent.KEYCODE_UNKNOWN || event.getCharacters() == null) {
            return false;
        }

        handleTextInput(event.getCharacters());
        return true;
    }

    @Override
    public void handleTextInput(CharSequence text) {
        if (!canSendRemoteText() || text == null) return;
        String s = text.toString();
        if (s.isEmpty()) return;
        if (bottomStickyModifiers != 0 && s.length() == 1) {
            int mapped = mapAsciiCharToKeyCode(s.charAt(0));
            if (mapped != KeyEvent.KEYCODE_UNKNOWN) {
                byte mods = consumeStickyModifiersForChord((byte) 0);
                sendTouchChord(mapped, mods);
                return;
            }
        }
        if ("\n".equals(s) || "\r".equals(s) || "\r\n".equals(s)) {
            sendTouchChord(KeyEvent.KEYCODE_ENTER, consumeStickyModifiersForChord((byte) 0));
            return;
        }
        conn.sendUtf8Text(s);
        if (bottomStickyModifiers != 0 && !isStickyModifiersLocked()) {
            clearBottomStickyModifiers();
        }
    }

    @Override
    public boolean handleRemoteCtrlShortcut(int keyCode) {
        if (!canSendRemoteText() || keyCode == KeyEvent.KEYCODE_UNKNOWN) return false;
        byte mods = consumeStickyModifiersForChord(KeyboardPacket.MODIFIER_CTRL);
        sendTouchChord(keyCode, mods);
        return true;
    }

    private static int mapAsciiCharToKeyCode(char ch) {
        if (ch >= 'a' && ch <= 'z') return KeyEvent.KEYCODE_A + (ch - 'a');
        if (ch >= 'A' && ch <= 'Z') return KeyEvent.KEYCODE_A + (ch - 'A');
        if (ch >= '0' && ch <= '9') return KeyEvent.KEYCODE_0 + (ch - '0');
        switch (ch) {
            case ' ': return KeyEvent.KEYCODE_SPACE;
            case '\t': return KeyEvent.KEYCODE_TAB;
            case '\n': case '\r': return KeyEvent.KEYCODE_ENTER;
            case '-': return KeyEvent.KEYCODE_MINUS;
            case '=': return KeyEvent.KEYCODE_EQUALS;
            case '[': return KeyEvent.KEYCODE_LEFT_BRACKET;
            case ']': return KeyEvent.KEYCODE_RIGHT_BRACKET;
            case '\\': return KeyEvent.KEYCODE_BACKSLASH;
            case ';': return KeyEvent.KEYCODE_SEMICOLON;
            case '\'': return KeyEvent.KEYCODE_APOSTROPHE;
            case ',': return KeyEvent.KEYCODE_COMMA;
            case '.': return KeyEvent.KEYCODE_PERIOD;
            case '/': return KeyEvent.KEYCODE_SLASH;
            case '`': return KeyEvent.KEYCODE_GRAVE;
            default: return KeyEvent.KEYCODE_UNKNOWN;
        }
    }

    private TouchContext getTouchContext(int actionIndex)
    {
        if (actionIndex < touchContextMap.length) {
            return touchContextMap[actionIndex];
        }
        else {
            return null;
        }
    }

    private void onRemoteTap() { if (inputHints != null) inputHints.tapped(); }
    private boolean inPictureInPicture() {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.N && isInPictureInPictureMode();
    }

    private void updateInputHints() {
        if (inputHints != null) inputHints.setRunning(connected && activityResumed && !leavingStream && !inPictureInPicture());
    }
    private boolean canAutoShowKeyboard() {
        return prefConfig.autoTextKeyboard && canSendRemoteText() && !softwareKeyboardVisible && !pcKeyboardVisible() && !hasPhysicalKeyboard();
    }

    private void enableStreamInputCapture() {
        inputCaptureProvider.enableCapture(cursorVisible && !touchCursorActive);
    }

    private boolean hasPhysicalKeyboard() {
        Configuration config = getResources().getConfiguration();
        if (config.keyboard == Configuration.KEYBOARD_QWERTY &&
                config.hardKeyboardHidden == Configuration.HARDKEYBOARDHIDDEN_NO) {
            return true;
        }
        // Check enabled external alphabetic keyboards (USB / Bluetooth). Ignore disabled or
        // internal vendor stubs such as Xiaomi Pad's detached pogo-pin keyboard device.
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice device = InputDevice.getDevice(id);
            if (device == null || device.isVirtual()) continue;
            if (device.getKeyboardType() != InputDevice.KEYBOARD_TYPE_ALPHABETIC ||
                    !device.supportsSource(InputDevice.SOURCE_KEYBOARD)) {
                continue;
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                if (device.isExternal() && device.isEnabled()) return true;
            } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O_MR1) {
                if (device.isEnabled()) return true;
            }
        }
        return false;
    }

    @Override
    public void toggleKeyboard() {
        if (inputHints != null) inputHints.cancelTap();
        openSoftwareKeyboard(false);
    }

    private void openSoftwareKeyboard(boolean automatic) {
        // Both edge menus and the gesture use this entry point. A visible rail owns
        // input and canSendRemoteText() rejects IME commits until it has closed.
        releaseActiveShortcutRailChord();
        setStreamMenuOpen(false, false);
        setShortcutRailOpen(false, false);
        updateSoftwareKeyboardState();
        if (automatic && (softwareKeyboardVisible || !canAutoShowKeyboard())) return;
        if (usePcKeyboard) {
            if (pcKeyboardVisible()) {
                if (!automatic) hidePcKeyboard();
            } else if (canSendRemoteText()) showPcKeyboard();
            return;
        }
        LimeLog.info(softwareKeyboardVisible ? "Hiding software keyboard" : "Showing software keyboard");
        // Release pointer capture before opening the IME. On some Android 16 devices, the
        // first IME window is visible but cannot receive touch while capture is still active.
        inputCaptureProvider.disableCapture();

        InputMethodManager inputManager =
                (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
        if (softwareKeyboardVisible) {
            inputManager.hideSoftInputFromWindow(streamView.getWindowToken(), 0);
            streamView.setTextInputEnabled(false);
            return;
        }

        // StreamView exposes an InputConnection that forwards committed IME text to the PC.
        // Explicitly restart and show the IME instead of toggleSoftInput(), whose behavior is
        // inconsistent when an overlay button temporarily owned focus.
        streamView.setTextInputEnabled(true);
        streamView.requestFocus();
        inputManager.restartInput(streamView);
        streamView.postDelayed(() -> {
            if (!canSendRemoteText() || !streamView.onCheckIsTextEditor()) return;
            if (automatic && !canAutoShowKeyboard()) {
                if (!softwareKeyboardVisible) {
                    streamView.setTextInputEnabled(false);
                    if (grabbedInput) enableStreamInputCapture();
                }
                return;
            }
            streamView.requestFocus();
            // Use explicit flag (0) for confirmed editable-field taps: SHOW_IMPLICIT is
            // silently ignored by several Android/OEM IMEs after manual dismissal or when
            // re-tapping an already-focused text box.
            inputManager.showSoftInput(streamView, 0);
        }, 100);
    }

    boolean usesBottomShortcuts() {
        return !television && UiHelper.isTouchscreenClient(this);
    }

    private void setupBottomShortcuts(LinearLayout keyboardCard) {
        SharedPreferences prefs = layoutPrefs;
        SharedPreferences settings = android.preference.PreferenceManager.getDefaultSharedPreferences(this);
        usePcKeyboard = prefs.getBoolean(StreamLayout.PC, false);
        bottomShortcutBar = findViewById(R.id.bottomShortcutBar);
        bottomShortcutBar.addOnLayoutChangeListener((view, left, top, right, bottom, oldLeft, oldTop, oldRight, oldBottom) -> {
            if (bottom - top != oldBottom - oldTop) updateBottomShortcuts();
        });
        bottomShortcutCollapsed = StreamLayout.barCollapsed(prefs);
        rebuildBottomShortcuts();
        bottomShortcutsEnabled = StreamLayout.barEnabled(prefs);
        updateBottomShortcuts();

        boolean zh = GameStreamBentoUiHelper.isChineseLocale(this);
        final GameStreamBentoUiHelper.BentoToggleChip[] kbChips = new GameStreamBentoUiHelper.BentoToggleChip[3];
        kbChips[0] = new GameStreamBentoUiHelper.BentoToggleChip(
                this, zh ? "⌨ 自动键盘" : "⌨ Auto IME", prefConfig.autoTextKeyboard, v -> {
            boolean enabled = !kbChips[0].isActive();
            kbChips[0].setActive(enabled);
            prefConfig.autoTextKeyboard = enabled;
            com.limelight.preferences.HostStreamPreferences.putBoolean(
                    this, currentHostUuid(), "checkbox_auto_text_keyboard", enabled);
            showStreamToast(zh
                    ? (enabled ? "点文本框自动弹键盘 · 已开启" : "点文本框自动弹键盘 · 已关闭")
                    : (enabled ? "Auto keyboard · ON" : "Auto keyboard · OFF"));
        });
        kbChips[1] = new GameStreamBentoUiHelper.BentoToggleChip(
                this, zh ? "▤ 底部栏" : "▤ Bottom Bar", bottomShortcutsEnabled, v -> {
            boolean enabled = !kbChips[1].isActive();
            kbChips[1].setActive(enabled);
            StreamLayout.syncBarEnabled(prefs, enabled);
            bottomShortcutsEnabled = enabled;
            if (enabled) {
                bottomShortcutCollapsed = false;
                prefs.edit().putBoolean(StreamLayout.BAR_COLLAPSED, false).apply();
            }
            updateBottomShortcuts();
            showStreamToast(zh
                    ? (enabled ? "底部快捷键栏 · 已显示" : "底部快捷键栏 · 已隐藏")
                    : (enabled ? "Bottom shortcut bar · ON" : "Bottom shortcut bar · OFF"));
        });
        kbChips[2] = new GameStreamBentoUiHelper.BentoToggleChip(
                this, zh ? "⌨ PC键盘" : "⌨ PC Keys", usePcKeyboard, v -> {
            boolean enabled = !kbChips[2].isActive();
            kbChips[2].setActive(enabled);
            usePcKeyboard = enabled;
            prefs.edit().putBoolean(StreamLayout.PC, enabled).apply();
            showStreamToast(zh
                    ? (enabled ? "已切换内置 PC 键盘" : "已切换系统输入法")
                    : (enabled ? "Switched to built-in PC keyboard" : "Switched to system keyboard"));
            setStreamMenuOpen(false, false);
            if (enabled) {
                showPcKeyboard();
            } else {
                hidePcKeyboard();
            }
        });
        GameStreamBentoUiHelper.addChipRow(this, keyboardCard, zh ? "快捷开关" : "Quick Toggles", null, kbChips);
    }

    private boolean bottomShortcutCollapsed;
    private byte bottomStickyModifiers;
    private final List<android.widget.Button> bottomModifierChips = new ArrayList<>();
    private TextView bottomShortcutExpandPill;
    private final Handler edgeDimHandler = new Handler(Looper.getMainLooper());
    private final Runnable edgeDimRunnable = this::applyEdgeHandleIdleDim;
    private TextView orientationMenuButton;

    private void rebuildBottomShortcuts() {
        if (bottomShortcutBar == null) return;
        boolean darkBar = UiHelper.isDarkThemeResolved(this);
        bottomShortcutBar.setBackgroundResource(darkBar
                ? R.drawable.bg_bottom_shortcut_bar_dark
                : R.drawable.bg_bottom_shortcut_bar);
        boolean twoRows = layoutPrefs.getBoolean(StreamLayout.TWO_ROWS, false);
        bottomShortcutBar.removeAllViews();
        bottomModifierChips.clear();

        // Single sleek row: sticky modifiers | shortcuts | custom + controls.
        android.widget.HorizontalScrollView chipScroll = new android.widget.HorizontalScrollView(this);
        chipScroll.setHorizontalScrollBarEnabled(false);
        chipScroll.setOverScrollMode(View.OVER_SCROLL_NEVER);
        LinearLayout controlRow = new LinearLayout(this);
        controlRow.setOrientation(LinearLayout.HORIZONTAL);
        controlRow.setGravity(android.view.Gravity.CENTER_VERTICAL);
        controlRow.setPadding(dpToPixels(2), dpToPixels(1), dpToPixels(2), dpToPixels(1));
        chipScroll.addView(controlRow);

        addBottomStickyModifierChip(controlRow, "Ctrl", KeyboardPacket.MODIFIER_CTRL);
        addBottomStickyModifierChip(controlRow, "Alt", KeyboardPacket.MODIFIER_ALT);
        addBottomStickyModifierChip(controlRow, "Shift", KeyboardPacket.MODIFIER_SHIFT);
        addBottomStickyModifierChip(controlRow, "Win", KeyboardPacket.MODIFIER_META);

        android.widget.Button capsBtn = createBottomControlChip("Caps", "大小写锁定 (Caps Lock)");
        capsBtn.setOnClickListener(v -> sendTouchChord(KeyEvent.KEYCODE_CAPS_LOCK, (byte) 0));
        controlRow.addView(capsBtn);

        View divider = new View(this);
        divider.setBackgroundColor(darkBar ? 0x2EFFFFFF : 0x1F0F172A);
        LinearLayout.LayoutParams divLp = new LinearLayout.LayoutParams(
                Math.max(1, dpToPixels(1)), dpToPixels(18));
        divLp.setMargins(dpToPixels(4), 0, dpToPixels(6), 0);
        controlRow.addView(divider, divLp);

        List<String> actions = keySettings.shortcutOrder();
        if (!twoRows) {
            for (String action : actions) {
                addBottomKey(controlRow, action, false);
            }
        }

        for (com.limelight.piulink.KeyboardCustomization.CustomShortcut custom : keySettings.customShortcuts()) {
            android.widget.Button customBtn = createBottomControlChip(custom.displayLabel(), custom.displayLabel());
            customBtn.setOnClickListener(v -> {
                byte mergedMods = consumeStickyModifiersForChord(custom.modifiers);
                sendTouchChord(custom.keyCode, mergedMods);
            });
            customBtn.setOnLongClickListener(v -> {
                new android.app.AlertDialog.Builder(this)
                        .setTitle("删除自定义快捷键")
                        .setMessage("确定删除「" + custom.displayLabel() + "」吗？")
                        .setNegativeButton("取消", null)
                        .setPositiveButton("删除", (d, w) -> {
                            keySettings.removeCustomShortcut(custom.id);
                            rebuildBottomShortcuts();
                        })
                        .show();
                return true;
            });
            controlRow.addView(customBtn);
        }

        View endDivider = new View(this);
        endDivider.setBackgroundColor(darkBar ? 0x2EFFFFFF : 0x1F0F172A);
        LinearLayout.LayoutParams endDivLp = new LinearLayout.LayoutParams(
                Math.max(1, dpToPixels(1)), dpToPixels(18));
        endDivLp.setMargins(dpToPixels(4), 0, dpToPixels(6), 0);
        controlRow.addView(endDivider, endDivLp);

        android.widget.Button addBtn = createBottomControlChip("+", "添加自定义快捷键");
        addBtn.setOnClickListener(v -> com.limelight.piulink.StreamCustomShortcutDialog.show(this, (label, keyCode, mods) -> {
            keySettings.addCustomShortcut(label, keyCode, mods);
            rebuildBottomShortcuts();
            showStreamToast("已添加自定义快捷键");
        }));
        controlRow.addView(addBtn);

        android.widget.Button dragBtn = createBottomControlChip("↕", "上下拖动快捷栏位置");
        installBottomBarDragHandle(dragBtn);
        controlRow.addView(dragBtn);

        android.widget.Button collapseBtn = createBottomControlChip("⌄", "收起底部快捷栏");
        collapseBtn.setOnClickListener(v -> {
            bottomShortcutCollapsed = true;
            layoutPrefs.edit().putBoolean(StreamLayout.BAR_COLLAPSED, true).apply();
            updateBottomShortcuts();
            showStreamToast("快捷栏已收起，点击底部小标可快速展开");
        });
        controlRow.addView(collapseBtn);

        LinearLayout.LayoutParams ctrlLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        bottomShortcutBar.addView(chipScroll, ctrlLp);

        if (twoRows) {
            int perRow = (actions.size() + 1) / 2;
            for (int first = 0; first < actions.size(); first += perRow) {
                LinearLayout row = new LinearLayout(this);
                bottomShortcutBar.addView(row, LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
                for (int i = first; i < Math.min(first + perRow, actions.size()); i++) {
                    addBottomKey(row, actions.get(i), true);
                }
            }
        }
        refreshBottomModifierChips();
    }

    private android.widget.Button createBottomControlChip(String text, String desc) {
        boolean darkBar = UiHelper.isDarkThemeResolved(this);
        android.widget.Button btn = new android.widget.Button(this);
        btn.setText(text);
        btn.setContentDescription(desc);
        btn.setAllCaps(false);
        btn.setTextSize(12f);
        btn.setTypeface(android.graphics.Typeface.create("sans-serif-medium", android.graphics.Typeface.NORMAL));
        btn.setLetterSpacing(0f);
        btn.setTextColor(darkBar ? 0xFFE2E8F0 : 0xFF1E293B);
        btn.setSingleLine(true);
        btn.setMinWidth(0);
        btn.setMinimumWidth(0);
        btn.setMinHeight(0);
        btn.setMinimumHeight(0);
        btn.setPadding(dpToPixels(10), 0, dpToPixels(10), 0);
        btn.setFocusable(false);
        btn.setStateListAnimator(null);
        btn.setElevation(0f);
        btn.setBackgroundTintList(null);
        btn.setBackgroundResource(darkBar
                ? R.drawable.bg_bottom_shortcut_key_dark
                : R.drawable.bg_bottom_shortcut_key);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, dpToPixels(30));
        lp.setMarginEnd(dpToPixels(5));
        btn.setLayoutParams(lp);
        return btn;
    }

    private boolean isStickyModifiersLocked() {
        return layoutPrefs != null && layoutPrefs.getBoolean(StreamLayout.LOCK_MODS, false);
    }

    private void syncStickyModifiers(byte next) {
        if (bottomStickyModifiers != next) {
            bottomStickyModifiers = next;
            refreshBottomModifierChips();
        }
        if (pcKeyboard != null && pcKeyboard.getModifiers() != next) {
            pcKeyboard.setModifiers(next);
        }
    }

    byte consumeStickyModifiersForChord(byte chordModifiers) {
        byte merged = (byte) (chordModifiers | bottomStickyModifiers);
        if (bottomStickyModifiers != 0 && !isStickyModifiersLocked()) {
            clearBottomStickyModifiers();
        }
        return merged;
    }

    private void addBottomStickyModifierChip(LinearLayout row, String label, byte modBit) {
        android.widget.Button chip = createBottomControlChip(label, label);
        chip.setTag(modBit);
        chip.setOnClickListener(v -> syncStickyModifiers((byte) (bottomStickyModifiers ^ modBit)));
        bottomModifierChips.add(chip);
        row.addView(chip);
    }

    private void refreshBottomModifierChips() {
        int inactiveText = UiHelper.isDarkThemeResolved(this) ? 0xFFE2E8F0 : 0xFF1E293B;
        for (android.widget.Button chip : bottomModifierChips) {
            byte bit = (Byte) chip.getTag();
            boolean active = (bottomStickyModifiers & bit) != 0;
            chip.setSelected(active);
            chip.setBackgroundTintList(active ? android.content.res.ColorStateList.valueOf(0xFF2563EB) : null);
            chip.setTextColor(active ? android.graphics.Color.WHITE : inactiveText);
        }
    }

    private void clearBottomStickyModifiers() {
        if (bottomStickyModifiers != 0) {
            bottomStickyModifiers = 0;
            refreshBottomModifierChips();
        }
        if (pcKeyboard != null && pcKeyboard.getModifiers() != 0) {
            pcKeyboard.setModifiers((byte) 0);
        }
    }

    private void installBottomBarDragHandle(View dragBtn) {
        dragBtn.setOnTouchListener(new View.OnTouchListener() {
            float startRawY;
            int startBottomDp;
            boolean dragging;
            @Override
            public boolean onTouch(View v, MotionEvent event) {
                float density = getResources().getDisplayMetrics().density;
                switch (event.getActionMasked()) {
                    case MotionEvent.ACTION_DOWN:
                        startRawY = event.getRawY();
                        startBottomDp = StreamLayout.BAR_BOTTOM.read(layoutPrefs);
                        dragging = false;
                        return true;
                    case MotionEvent.ACTION_MOVE:
                        float dy = startRawY - event.getRawY();
                        if (Math.abs(dy) > dpToPixels(4)) dragging = true;
                        if (dragging) {
                            int nextDp = Math.max(0, Math.min(96, startBottomDp + Math.round(dy / density)));
                            StreamLayout.BAR_BOTTOM.write(layoutPrefs, nextDp);
                            ViewGroup.LayoutParams raw = bottomShortcutBar.getLayoutParams();
                            if (raw instanceof ViewGroup.MarginLayoutParams) {
                                ((ViewGroup.MarginLayoutParams) raw).bottomMargin = dpToPixels(nextDp);
                                bottomShortcutBar.setLayoutParams(raw);
                                repositionEdgeControlsForObstruction();
                            }
                        }
                        return true;
                    case MotionEvent.ACTION_UP:
                    case MotionEvent.ACTION_CANCEL:
                        if (!dragging) {
                            showStreamToast("按住 ↕ 上下拖动可调节快捷栏高度");
                        }
                        return true;
                }
                return false;
            }
        });
    }

    private void ensureBottomShortcutExpandPill() {
        if (bottomShortcutExpandPill != null || !(getWindow().getDecorView().findViewById(android.R.id.content) instanceof FrameLayout)) {
            return;
        }
        FrameLayout content = (FrameLayout) getWindow().getDecorView().findViewById(android.R.id.content);
        TextView pill = new TextView(this);
        pill.setText("快捷键 ⌃");
        pill.setTextSize(11f);
        pill.setTextColor(0xFF1E293B);
        pill.setGravity(android.view.Gravity.CENTER);
        pill.setPadding(dpToPixels(12), dpToPixels(4), dpToPixels(12), dpToPixels(4));
        android.graphics.drawable.GradientDrawable bg = new android.graphics.drawable.GradientDrawable();
        bg.setColor(0xEBFFFFFF);
        bg.setCornerRadius(dpToPixels(999));
        bg.setStroke(Math.max(1, dpToPixels(1)), 0x1F0F172A);
        pill.setBackground(bg);
        pill.setAlpha(0.88f);
        pill.setOnClickListener(v -> {
            bottomShortcutCollapsed = false;
            layoutPrefs.edit().putBoolean(StreamLayout.BAR_COLLAPSED, false).apply();
            updateBottomShortcuts();
        });
        FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.WRAP_CONTENT, FrameLayout.LayoutParams.WRAP_CONTENT,
                android.view.Gravity.BOTTOM | android.view.Gravity.CENTER_HORIZONTAL);
        lp.bottomMargin = computeBottomPillMargin(0);
        content.addView(pill, lp);
        bottomShortcutExpandPill = pill;
    }

    private int computeBottomPillMargin(int barLift) {
        int navBottomInset = 0;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R && keyboardLayoutRoot != null) {
            android.view.WindowInsets insets = keyboardLayoutRoot.getRootWindowInsets();
            if (insets != null) {
                navBottomInset = insets.getInsets(android.view.WindowInsets.Type.navigationBars()).bottom;
            }
        } else if (keyboardLayoutRoot != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            android.view.WindowInsets insets = keyboardLayoutRoot.getRootWindowInsets();
            if (insets != null) {
                navBottomInset = insets.getStableInsetBottom();
            }
        }
        return Math.max(navBottomInset + dpToPixels(6), barLift + dpToPixels(8));
    }

    SharedPreferences layoutPrefs;
    private final SharedPreferences.OnSharedPreferenceChangeListener keyboardLayoutChange = (prefs, key) -> {
        if (this.pcKeyboard == null || isFinishing() || isDestroyed()) return;
        if (key == null || StreamLayout.LOCK_MODS.equals(key) || StreamLayout.FUNCTION_ROW.equals(key)
                || StreamLayout.KB_FONT.key().equals(key) || StreamLayout.KB_GAP.key().equals(key)
                || StreamLayout.KB_KEY_HEIGHT.key().equals(key) || StreamLayout.KB_WIDTH.key().equals(key)) {
            bindPcKeyboard();
            if (pcKeyboardVisible()) sizePcKeyboard(getWindow().getDecorView().getWidth());
        }
    };
    private LinearLayout bottomShortcutBar;
    private boolean usePcKeyboard;
    private com.limelight.piulink.PcKeyboardView pcKeyboard;

    private boolean pcKeyboardVisible() {
        return pcKeyboard != null && pcKeyboard.getVisibility() == View.VISIBLE;
    }

    private void hidePcKeyboard() {
        if (!pcKeyboardVisible()) return;
        if (!isStickyModifiersLocked()) {
            clearBottomStickyModifiers();
        }
        pcKeyboard.setVisibility(View.GONE);
        updateSoftwareKeyboardState();
        if (activityResumed && grabbedInput && !softwareKeyboardVisible) enableStreamInputCapture();
    }

    private void bindPcKeyboard() {
        if (pcKeyboard == null) return;
        pcKeyboard.setModifiers(bottomStickyModifiers);
        pcKeyboard.bind(
                (code, mods) -> sendTouchChord(code, consumeStickyModifiersForChord(mods)),
                this::hidePcKeyboard,
                this::syncStickyModifiers);
    }

    private void showPcKeyboard() {
        if (pcKeyboard == null) {
            pcKeyboard = (com.limelight.piulink.PcKeyboardView) ((android.view.ViewStub) findViewById(R.id.pcKeyboardStub)).inflate();
        }
        bindPcKeyboard();
        streamView.setTextInputEnabled(false);
        ((InputMethodManager) getSystemService(INPUT_METHOD_SERVICE)).hideSoftInputFromWindow(streamView.getWindowToken(), 0);
        inputCaptureProvider.disableCapture();
        sizePcKeyboard(getWindow().getDecorView().getWidth());
        pcKeyboard.setVisibility(View.VISIBLE);
        pcKeyboard.post(this::updateSoftwareKeyboardState);
    }

    private boolean bottomShortcutsEnabled;
    private int currentKeyboardBarLift;
    private boolean compactLandscapeImeActive;
    private TextView compactImeHideKeyboardPill;

    private void hideKeyboard() {
        if (pcKeyboardVisible()) {
            hidePcKeyboard();
            return;
        }
        InputMethodManager inputManager =
                (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
        if (inputManager != null && streamView != null) {
            inputManager.hideSoftInputFromWindow(streamView.getWindowToken(), 0);
        }
        if (streamView != null) {
            streamView.setTextInputEnabled(false);
        }
    }

    private void updateCompactImeHideKeyboardPill(boolean show) {
        if (!show) {
            if (compactImeHideKeyboardPill != null) {
                compactImeHideKeyboardPill.setVisibility(View.GONE);
            }
            return;
        }
        View contentView = getWindow().getDecorView().findViewById(android.R.id.content);
        if (!(contentView instanceof FrameLayout)) {
            return;
        }
        FrameLayout content = (FrameLayout) contentView;
        if (compactImeHideKeyboardPill == null) {
            TextView pill = new TextView(this);
            pill.setText(R.string.compact_ime_hide_keyboard);
            pill.setTextSize(12f);
            pill.setTypeface(android.graphics.Typeface.create("sans-serif-medium", android.graphics.Typeface.NORMAL));
            pill.setTextColor(0xFFFFFFFF);
            pill.setGravity(android.view.Gravity.CENTER);
            pill.setPadding(dpToPixels(12), dpToPixels(5), dpToPixels(12), dpToPixels(5));
            android.graphics.drawable.GradientDrawable bg = new android.graphics.drawable.GradientDrawable();
            bg.setColor(0xCC0F172A);
            bg.setCornerRadius(dpToPixels(999));
            bg.setStroke(Math.max(1, dpToPixels(1)), 0x38FFFFFF);
            pill.setBackground(bg);
            pill.setElevation(dpToPixels(8));
            pill.setOnClickListener(v -> hideKeyboard());
            FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(
                    FrameLayout.LayoutParams.WRAP_CONTENT,
                    FrameLayout.LayoutParams.WRAP_CONTENT,
                    android.view.Gravity.TOP | android.view.Gravity.END);
            content.addView(pill, lp);
            compactImeHideKeyboardPill = pill;
        }
        int topInset = 0;
        int rightInset = 0;
        if (keyboardLayoutRoot != null) {
            android.view.WindowInsets insets = Build.VERSION.SDK_INT >= Build.VERSION_CODES.M
                    ? keyboardLayoutRoot.getRootWindowInsets()
                    : null;
            if (insets != null) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    android.graphics.Insets sys = insets.getInsets(
                            android.view.WindowInsets.Type.statusBars()
                                    | android.view.WindowInsets.Type.displayCutout());
                    topInset = sys.top;
                    rightInset = sys.right;
                } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                    topInset = insets.getStableInsetTop();
                    rightInset = insets.getStableInsetRight();
                    android.view.DisplayCutout cutout = insets.getDisplayCutout();
                    if (cutout != null) {
                        topInset = Math.max(topInset, cutout.getSafeInsetTop());
                        rightInset = Math.max(rightInset, cutout.getSafeInsetRight());
                    }
                } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                    topInset = insets.getStableInsetTop();
                    rightInset = insets.getStableInsetRight();
                }
            }
        }
        ViewGroup.LayoutParams rawLp = compactImeHideKeyboardPill.getLayoutParams();
        if (rawLp instanceof FrameLayout.LayoutParams) {
            FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) rawLp;
            int desiredTop = topInset + dpToPixels(8);
            int desiredEnd = rightInset + dpToPixels(10);
            if (lp.topMargin != desiredTop || lp.getMarginEnd() != desiredEnd) {
                lp.topMargin = desiredTop;
                lp.setMarginEnd(desiredEnd);
                compactImeHideKeyboardPill.setLayoutParams(lp);
            }
        }
        compactImeHideKeyboardPill.setVisibility(View.VISIBLE);
    }

    private void updateBottomShortcuts() {
        if (bottomShortcutBar != null) {
            boolean suppressedByKeyboard = (compactLandscapeImeActive
                    || layoutPrefs.getBoolean(StreamLayout.HIDE_BAR, false))
                    && (softwareKeyboardVisible || pcKeyboardVisible());
            boolean barActive = bottomShortcutsEnabled && !isHidingOverlays && !suppressedByKeyboard;
            boolean barVisible = barActive && !bottomShortcutCollapsed;
            int nextVisibility = barVisible ? View.VISIBLE : View.GONE;
            boolean visibilityChanged = bottomShortcutBar.getVisibility() != nextVisibility;
            if (visibilityChanged && !barVisible) clearBottomStickyModifiers();
            bottomShortcutBar.setVisibility(nextVisibility);
            if (barActive && bottomShortcutCollapsed) {
                ensureBottomShortcutExpandPill();
                if (bottomShortcutExpandPill != null) {
                    ViewGroup.LayoutParams rawLp = bottomShortcutExpandPill.getLayoutParams();
                    if (rawLp instanceof FrameLayout.LayoutParams) {
                        int lift = (int) Math.max(0f, -bottomShortcutBar.getTranslationY());
                        int desiredMargin = computeBottomPillMargin(lift);
                        if (((FrameLayout.LayoutParams) rawLp).bottomMargin != desiredMargin) {
                            ((FrameLayout.LayoutParams) rawLp).bottomMargin = desiredMargin;
                            bottomShortcutExpandPill.setLayoutParams(rawLp);
                        }
                    }
                    bottomShortcutExpandPill.setVisibility(View.VISIBLE);
                }
            } else if (bottomShortcutExpandPill != null) {
                bottomShortcutExpandPill.setVisibility(View.GONE);
            }
            if (virtualController != null) {
                int barHeight = barVisible
                        ? (bottomShortcutBar.getHeight() > 0 ? bottomShortcutBar.getHeight() : dpToPixels(56))
                        : 0;
                virtualController.setBottomSafeClearance(barHeight);
                if (visibilityChanged) {
                    virtualController.refreshLayout();
                }
            }
            if (micBadge != null && !prefConfig.onscreenController) {
                android.widget.FrameLayout.LayoutParams badge = (android.widget.FrameLayout.LayoutParams) micBadge.getLayoutParams();
                int margin = dpToPixels(12);
                if (badge.bottomMargin != margin) {
                    badge.bottomMargin = margin;
                    micBadge.setLayoutParams(badge);
                }
            }
            repositionEdgeControlsForObstruction();
        }
    }

    private void addBottomKey(LinearLayout keys, String action, boolean twoRows) {
        android.widget.Button key = new android.widget.Button(this);
        key.setAllCaps(false);
        ShortcutChord configured = keySettings.chord(action);
        String full = com.limelight.piulink.KeyboardCustomization.label(configured);
        String label = full.replace("ESCAPE", "Esc").replace("TAB", "Tab");
        key.setText(label);
        key.setContentDescription(full);
        key.setTextSize((twoRows ? StreamLayout.DOUBLE_FONT : StreamLayout.BAR_FONT).read(layoutPrefs));
        key.setTypeface(android.graphics.Typeface.create("sans-serif-medium", android.graphics.Typeface.NORMAL));
        key.setLetterSpacing(0f);
        boolean darkBar = UiHelper.isDarkThemeResolved(this);
        key.setTextColor(darkBar ? 0xFFE2E8F0 : 0xFF1E293B);
        key.setSingleLine(true);
        key.setMinWidth(0);
        key.setMinimumWidth(0);
        key.setMinHeight(0);
        key.setMinimumHeight(0);
        key.setPadding(dpToPixels(10), 0, dpToPixels(10), 0);
        key.setFocusable(false);
        key.setStateListAnimator(null);
        key.setElevation(0f);
        key.setBackgroundTintList(null);
        key.setBackgroundResource(darkBar
                ? R.drawable.bg_bottom_shortcut_key_dark
                : R.drawable.bg_bottom_shortcut_key);
        key.setOnClickListener(v -> {
            sendTouchChord(configured.getKeyCode(), consumeStickyModifiersForChord(configured.getModifiers()));
        });
        LinearLayout.LayoutParams size;
        if (!twoRows) {
            size = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT, dpToPixels(30));
            size.setMarginEnd(dpToPixels(5));
        } else {
            float naturalText = key.getPaint().measureText(label);
            int width = Math.max(dpToPixels(32), (int) Math.ceil(naturalText) + dpToPixels(16));
            size = new LinearLayout.LayoutParams(
                    width, dpToPixels(StreamLayout.DOUBLE_HEIGHT.read(layoutPrefs)), width);
            int margin = dpToPixels(StreamLayout.BAR_GAP.read(layoutPrefs));
            size.setMargins(margin, margin, margin, margin);
            key.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
                float available = Math.max(1, r - l - key.getPaddingLeft() - key.getPaddingRight());
                float scale = Math.min(1f, available / Math.max(naturalText, 1f));
                if (key.getTextScaleX() != scale) key.setTextScaleX(scale);
            });
        }
        keys.addView(key, size);
    }


    private Runnable pendingTouchChordRelease;
    private int pendingTouchChordKeyCode = KeyEvent.KEYCODE_UNKNOWN;
    private byte pendingTouchChordModifiers;
    private long touchChordSeq;

    private synchronized void cancelPendingTouchChordRelease() {
        if (pendingTouchChordRelease != null && streamView != null) {
            streamView.removeCallbacks(pendingTouchChordRelease);
        }
        pendingTouchChordRelease = null;
        pendingTouchChordKeyCode = KeyEvent.KEYCODE_UNKNOWN;
        pendingTouchChordModifiers = 0;
    }

    private synchronized void flushPendingTouchChordRelease() {
        if (pendingTouchChordKeyCode == KeyEvent.KEYCODE_UNKNOWN) return;
        int prevKey = pendingTouchChordKeyCode;
        byte prevMods = pendingTouchChordModifiers;
        cancelPendingTouchChordRelease();
        if (conn != null && keyboardTranslator != null) {
            sendTranslatedShortcutKey(BOTTOM_KEYS, prevKey, KeyboardPacket.KEY_UP);
            sendShortcutModifiers(BOTTOM_KEYS, prevMods, false);
        }
    }

    private void sendTouchChord(int keyCode, byte modifiers) {
        if (!canSendRemoteText() || keyboardTranslator == null) return;
        flushPendingTouchChordRelease();
        short translated = keyboardTranslator.translate(keyCode, -1);
        if (translated == 0 || forwardedKeys.isPressed(translated)) return;
        sendShortcutModifiers(BOTTOM_KEYS, modifiers, true);
        if (!sendTranslatedShortcutKey(BOTTOM_KEYS, keyCode, KeyboardPacket.KEY_DOWN)) {
            sendShortcutModifiers(BOTTOM_KEYS, modifiers, false);
            return;
        }
        if (modifiers != 0 && streamView != null) {
            pendingTouchChordKeyCode = keyCode;
            pendingTouchChordModifiers = modifiers;
            final long seq = ++touchChordSeq;
            Runnable releaseTask = () -> {
                if (seq != touchChordSeq || isFinishing() || isDestroyed()) return;
                flushPendingTouchChordRelease();
            };
            pendingTouchChordRelease = releaseTask;
            streamView.postDelayed(releaseTask, 60);
        } else {
            sendTranslatedShortcutKey(BOTTOM_KEYS, keyCode, KeyboardPacket.KEY_UP);
            sendShortcutModifiers(BOTTOM_KEYS, modifiers, false);
        }
    }

    private void setupSoftwareKeyboardTracking() {
        getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_NOTHING |
                WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_HIDDEN);
        keyboardLayoutRoot = getWindow().getDecorView();
        keyboardLayoutListener = this::updateSoftwareKeyboardState;
        keyboardLayoutRoot.getViewTreeObserver()
                .addOnGlobalLayoutListener(keyboardLayoutListener);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            streamView.setOnApplyWindowInsetsListener((view, insets) -> {
                view.post(this::updateSoftwareKeyboardState);
                return view.onApplyWindowInsets(insets);
            });
        }
    }

    private void updateSoftwareKeyboardState() {
        if (keyboardLayoutRoot == null || streamView == null || keyboardLayoutRoot.getHeight() == 0) {
            return;
        }

        Rect visibleFrame = new Rect();
        keyboardLayoutRoot.getWindowVisibleDisplayFrame(visibleFrame);
        int obscuredHeight = keyboardLayoutRoot.getHeight() - visibleFrame.bottom;
        boolean nowVisible = obscuredHeight > keyboardLayoutRoot.getHeight() * 0.18f;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            android.view.WindowInsets insets = keyboardLayoutRoot.getRootWindowInsets();
            if (insets != null) {
                int ime = android.view.WindowInsets.Type.ime();
                nowVisible = insets.isVisible(ime);
                int inset = insets.getInsets(ime).bottom;
                if (nowVisible && inset > 0) {
                    int[] location = new int[2];
                    keyboardLayoutRoot.getLocationOnScreen(location);
                    visibleFrame.bottom = Math.min(visibleFrame.bottom, location[1] + keyboardLayoutRoot.getHeight() - inset);
                }
            }
        }
        boolean changed = nowVisible != softwareKeyboardVisible;
        softwareKeyboardVisible = nowVisible;
        View parent = (View)streamView.getParent();
        int[] origin = new int[2];
        parent.getLocationOnScreen(origin);
        int left = -streamView.getLeft(), top = -streamView.getTop();
        View rootColumn = parent.getParent() instanceof View ? (View) parent.getParent() : parent;
        int[] rootOrigin = new int[2];
        rootColumn.getLocationOnScreen(rootOrigin);
        int bottom = parent.getHeight() + top;
        if (nowVisible) {
            int maxBottom = Math.max(parent.getHeight(), rootColumn.getHeight()) + top;
            bottom = Math.min(maxBottom, visibleFrame.bottom - origin[1] + top);
        }
        int visibleHeight = Math.max(0, bottom - top);
        float density = getResources().getDisplayMetrics().density;
        boolean nextCompactLandscapeIme = nowVisible
                && !pcKeyboardVisible()
                && rootColumn.getWidth() > rootColumn.getHeight()
                && (visibleHeight < Math.round(240f * density)
                        || visibleHeight < rootColumn.getHeight() * 0.48f);
        boolean compactChanged = nextCompactLandscapeIme != compactLandscapeImeActive;
        compactLandscapeImeActive = nextCompactLandscapeIme;
        updateCompactImeHideKeyboardPill(compactLandscapeImeActive);
        int keyboardHeight = nowVisible ? Math.max(0, origin[1] + parent.getHeight() - visibleFrame.bottom) : 0;
        int barLift = nowVisible ? Math.max(0, rootOrigin[1] + rootColumn.getHeight() - visibleFrame.bottom) : 0;
        if (pcKeyboardVisible()) {
            keyboardHeight = Math.max(keyboardHeight, pcKeyboard.getHeight());
            barLift = Math.max(barLift, pcKeyboard.getHeight());
            bottom = Math.min(bottom, parent.getHeight() + top - keyboardHeight);
        }
        boolean liftChanged = barLift != currentKeyboardBarLift;
        currentKeyboardBarLift = barLift;
        if (bottomShortcutBar != null) {
            bottomShortcutBar.setTranslationY(-barLift);
            if (changed || compactChanged) {
                applyTouchLayout(rootColumn.getWidth(), rootColumn.getHeight());
            } else if (liftChanged) {
                repositionEdgeControlsForObstruction(rootColumn.getHeight());
            }
            updateBottomShortcuts();
        } else if (changed || liftChanged || compactChanged) {
            repositionEdgeControlsForObstruction(rootColumn.getHeight());
        }
        viewport.layout(streamView.getWidth(), streamView.getHeight(), left, top,
                parent.getWidth() + left, bottom, nowVisible || pcKeyboardVisible());
        applyViewport();
        if (!changed) return;
        updatePointerTracking();
        if (!nowVisible) {
            streamView.setTextInputEnabled(false);
            if (activityResumed && !leavingStream && !inPictureInPicture()) hideSystemUi(250);
            if (grabbedInput) {
                streamView.postDelayed(() -> {
                    if (grabbedInput && !softwareKeyboardVisible && !pcKeyboardVisible() && activityResumed && !leavingStream) enableStreamInputCapture();
                }, 150);
            }
        }
        getWindow().getDecorView().post(this::applyResponsiveStreamOverlayLayout);
    }

    private void sizePcKeyboard(int width) {
        if (pcKeyboard == null || width <= 0) return;
        FrameLayout.LayoutParams params = (FrameLayout.LayoutParams) pcKeyboard.getLayoutParams();
        int desired = width * StreamLayout.KB_WIDTH.read(layoutPrefs) / 100;
        if (params.width != desired) {
            params.gravity = android.view.Gravity.BOTTOM | android.view.Gravity.CENTER_HORIZONTAL;
            params.width = desired;
            pcKeyboard.setLayoutParams(params);
        }
    }

    private int edgeControlContainerHeight() {
        if (streamMenuHandle != null && streamMenuHandle.getParent() instanceof View) {
            int h = ((View) streamMenuHandle.getParent()).getHeight();
            if (h > 0) return h;
        }
        View decor = getWindow().getDecorView();
        return decor != null ? decor.getHeight() : 0;
    }

    private int computeEdgeControlBottomObstruction() {
        int obstruction = Math.max(0, currentKeyboardBarLift);
        boolean barVisible = bottomShortcutBar != null && bottomShortcutBar.getVisibility() == View.VISIBLE;
        if (barVisible) {
            int barHeight = bottomShortcutBar.getHeight();
            if (barHeight <= 0) {
                barHeight = bottomShortcutBar.getMeasuredHeight();
            }
            if (barHeight <= 0) {
                boolean twoRows = layoutPrefs != null && layoutPrefs.getBoolean(StreamLayout.TWO_ROWS, false);
                barHeight = dpToPixels(twoRows ? 76 : 42);
            }
            int barBottomMargin = 0;
            ViewGroup.LayoutParams rawBarParams = bottomShortcutBar.getLayoutParams();
            if (rawBarParams instanceof ViewGroup.MarginLayoutParams) {
                barBottomMargin = Math.max(0, ((ViewGroup.MarginLayoutParams) rawBarParams).bottomMargin);
            }
            obstruction += barHeight + barBottomMargin;
        }
        if (obstruction > 0) {
            obstruction += dpToPixels(12);
        }
        return obstruction;
    }

    private void repositionEdgeControlsForObstruction() {
        repositionEdgeControlsForObstruction(edgeControlContainerHeight());
    }

    private void repositionEdgeControlsForObstruction(int windowHeight) {
        if (windowHeight <= 0 || layoutPrefs == null) return;
        int bottomObstruction = computeEdgeControlBottomObstruction();
        if (streamMenuHandle != null && streamMenuHandle.getLayoutParams() instanceof FrameLayout.LayoutParams) {
            FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) streamMenuHandle.getLayoutParams();
            int handleHeight = dpToPixels(StreamLayout.LEFT_HEIGHT.read(layoutPrefs));
            int nextTop = StreamLayout.computeEdgeControlTopMargin(
                    windowHeight, handleHeight, StreamLayout.LEFT_Y.read(layoutPrefs), bottomObstruction);
            if (lp.topMargin != nextTop || lp.height != handleHeight) {
                lp.height = handleHeight;
                lp.topMargin = nextTop;
                streamMenuHandle.setLayoutParams(lp);
            }
        }
        View dockContainer = rightDockContainer();
        LinearLayout dock = findViewById(R.id.streamQuickDock);
        if (dockContainer != null && dock != null && dockContainer.getLayoutParams() instanceof FrameLayout.LayoutParams) {
            FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) dockContainer.getLayoutParams();
            int buttonHeightPx = dpToPixels(StreamLayout.RIGHT_HEIGHT.read(layoutPrefs));
            int itemCount = Math.max(1, dock.getChildCount());
            int desiredHeightPx = buttonHeightPx * itemCount;
            int maxHeightPx = StreamLayout.computeEdgeControlMaxHeight(
                    windowHeight, buttonHeightPx, bottomObstruction);
            int nextHeight = Math.min(desiredHeightPx, maxHeightPx);
            int nextTop = StreamLayout.computeEdgeControlTopMargin(
                    windowHeight, nextHeight, StreamLayout.RIGHT_Y.read(layoutPrefs), bottomObstruction);
            if (lp.topMargin != nextTop || lp.height != nextHeight) {
                lp.height = nextHeight;
                lp.topMargin = nextTop;
                dockContainer.setLayoutParams(lp);
            }
        }
    }

    private void sizeEdgeControl(View view, int widthPx, int heightPx, int y, int inset, boolean right, int windowHeight, int bottomObstruction) {
        if (view == null) return;
        FrameLayout.LayoutParams params = (FrameLayout.LayoutParams) view.getLayoutParams();
        params.width = widthPx;
        params.height = heightPx;
        params.gravity = android.view.Gravity.TOP | (right ? android.view.Gravity.END : android.view.Gravity.LEFT);
        params.topMargin = StreamLayout.computeEdgeControlTopMargin(windowHeight, params.height, y, bottomObstruction);
        if (right) params.setMarginEnd(dpToPixels(inset));
        else params.leftMargin = dpToPixels(inset);
        view.setLayoutParams(params);
    }

    private void applyTouchLayout(int width, int height) {
        if (bottomShortcutBar == null) return;
        sizePcKeyboard(width);
        ViewGroup.LayoutParams rawBarParams = bottomShortcutBar.getLayoutParams();
        if (rawBarParams instanceof ViewGroup.MarginLayoutParams) {
            ViewGroup.MarginLayoutParams bar = (ViewGroup.MarginLayoutParams) rawBarParams;
            bar.width = ViewGroup.LayoutParams.MATCH_PARENT;
            bar.leftMargin = 0;
            bar.rightMargin = 0;
            bar.bottomMargin = dpToPixels(StreamLayout.BAR_BOTTOM.read(layoutPrefs));
            bottomShortcutBar.setLayoutParams(bar);
        }
        int barPadX = dpToPixels(6) + Math.max(0, (width - dpToPixels(12)) * (100 - StreamLayout.BAR_WIDTH.read(layoutPrefs)) / 200);
        int barPadTop = dpToPixels(3);
        int barPadBottom = dpToPixels(2);
        bottomShortcutBar.setPadding(barPadX, barPadTop, barPadX, barPadBottom);
        int bottomObstruction = computeEdgeControlBottomObstruction();
        sizeEdgeControl(streamMenuHandle, dpToPixels(StreamLayout.LEFT_WIDTH.read(layoutPrefs)),
                dpToPixels(StreamLayout.LEFT_HEIGHT.read(layoutPrefs)),
                StreamLayout.LEFT_Y.read(layoutPrefs), StreamLayout.LEFT_INSET.read(layoutPrefs),
                false, height, bottomObstruction);
        installEdgeHandleDrag(streamMenuHandle, false, () -> setStreamMenuOpen(!streamMenuOpen, true));
        if (!streamMenuOpen && !isHidingOverlays) {
            streamMenuHandle.setVisibility(StreamLayout.leftHandleHidden(layoutPrefs) ? View.GONE : View.VISIBLE);
        }
        View dockContainer = rightDockContainer();
        LinearLayout dock = findViewById(R.id.streamQuickDock);
        if (dock == null || dockContainer == null) return;
        int buttonHeight = StreamLayout.RIGHT_HEIGHT.read(layoutPrefs);
        int buttonWidth = StreamLayout.RIGHT_WIDTH.read(layoutPrefs);
        int buttonHeightPx = dpToPixels(buttonHeight);
        int itemCount = Math.max(1, dock.getChildCount());
        int totalHeightPx = buttonHeightPx * itemCount;
        int maxHeightPx = StreamLayout.computeEdgeControlMaxHeight(height, buttonHeightPx, bottomObstruction);
        sizeEdgeControl(dockContainer, dpToPixels(buttonWidth), Math.min(totalHeightPx, maxHeightPx),
                StreamLayout.RIGHT_Y.read(layoutPrefs),
                StreamLayout.RIGHT_INSET.read(layoutPrefs), true, height, bottomObstruction);
        dockContainer.setVisibility((!isHidingOverlays && StreamLayout.rightDockEnabled(layoutPrefs))
                ? View.VISIBLE : View.GONE);
        int padding = dpToPixels(Math.max(6, Math.min(buttonHeight, buttonWidth) / 4));
        for (int i = 0; i < dock.getChildCount(); i++) {
            View child = dock.getChildAt(i);
            child.setLayoutParams(new LinearLayout.LayoutParams(-1, buttonHeightPx));
            child.setPadding(padding, padding, padding, padding);
            installRightDockChildDrag(child, dockContainer);
        }
        scheduleEdgeHandleIdleDim();
    }

    View rightDockContainer() {
        View scroll = findViewById(R.id.streamQuickDockScroll);
        return scroll != null ? scroll : findViewById(R.id.streamQuickDock);
    }

    private void scheduleEdgeHandleIdleDim() {
        edgeDimHandler.removeCallbacks(edgeDimRunnable);
        if (streamMenuHandle != null) streamMenuHandle.animate().alpha(1f).setDuration(120).start();
        View dock = rightDockContainer();
        if (dock != null) dock.animate().alpha(1f).setDuration(120).start();
        if (layoutPrefs != null && StreamLayout.handleAutoDim(layoutPrefs)) {
            edgeDimHandler.postDelayed(edgeDimRunnable, 4000);
        }
    }

    private void applyEdgeHandleIdleDim() {
        if (layoutPrefs == null || !StreamLayout.handleAutoDim(layoutPrefs) || streamMenuOpen || shortcutRailOpen) return;
        if (streamMenuHandle != null && streamMenuHandle.getVisibility() == View.VISIBLE) {
            streamMenuHandle.animate().alpha(0.35f).setDuration(260).start();
        }
        View dock = rightDockContainer();
        if (dock != null && dock.getVisibility() == View.VISIBLE) {
            dock.animate().alpha(0.35f).setDuration(260).start();
        }
    }

    private void installEdgeHandleDrag(View handle, boolean isRight, Runnable onClick) {
        if (handle == null) return;
        int slop = Math.max(android.view.ViewConfiguration.get(this).getScaledTouchSlop(), dpToPixels(14));
        handle.setOnTouchListener(new View.OnTouchListener() {
            float downRawY;
            int startTopMargin;
            boolean dragging;
            @Override
            public boolean onTouch(View v, MotionEvent event) {
                View decor = getWindow().getDecorView();
                int windowHeight = Math.max(1, decor.getHeight());
                FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) v.getLayoutParams();
                switch (event.getActionMasked()) {
                    case MotionEvent.ACTION_DOWN:
                        scheduleEdgeHandleIdleDim();
                        downRawY = event.getRawY();
                        startTopMargin = lp.topMargin;
                        dragging = false;
                        return true;
                    case MotionEvent.ACTION_MOVE:
                        float dy = event.getRawY() - downRawY;
                        if (!dragging && Math.abs(dy) > slop) dragging = true;
                        if (dragging) {
                            int fullMaxTop = Math.max(1, windowHeight - v.getHeight());
                            int allowedMaxTop = Math.max(0, windowHeight - computeEdgeControlBottomObstruction() - v.getHeight());
                            int nextTop = Math.max(0, Math.min(allowedMaxTop, Math.round(startTopMargin + dy)));
                            lp.topMargin = nextTop;
                            v.setLayoutParams(lp);
                            int percent = Math.round(nextTop * 100f / fullMaxTop);
                            (isRight ? StreamLayout.RIGHT_Y : StreamLayout.LEFT_Y).write(layoutPrefs, percent);
                        }
                        return true;
                    case MotionEvent.ACTION_UP:
                        scheduleEdgeHandleIdleDim();
                        if (!dragging && onClick != null) onClick.run();
                        return true;
                    case MotionEvent.ACTION_CANCEL:
                        scheduleEdgeHandleIdleDim();
                        return true;
                }
                return false;
            }
        });
    }

    private void installRightDockChildDrag(View child, View dockContainer) {
        if (child == null || dockContainer == null) return;
        int slop = android.view.ViewConfiguration.get(this).getScaledTouchSlop();
        child.setOnTouchListener(new View.OnTouchListener() {
            float downRawY;
            int startTopMargin;
            boolean dragging;
            @Override
            public boolean onTouch(View v, MotionEvent event) {
                View decor = getWindow().getDecorView();
                int windowHeight = Math.max(1, decor.getHeight());
                FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) dockContainer.getLayoutParams();
                switch (event.getActionMasked()) {
                    case MotionEvent.ACTION_DOWN:
                        scheduleEdgeHandleIdleDim();
                        downRawY = event.getRawY();
                        startTopMargin = lp.topMargin;
                        dragging = false;
                        return false;
                    case MotionEvent.ACTION_MOVE:
                        float dy = event.getRawY() - downRawY;
                        if (!dragging && Math.abs(dy) > slop) dragging = true;
                        if (dragging) {
                            int fullMaxTop = Math.max(1, windowHeight - dockContainer.getHeight());
                            int allowedMaxTop = Math.max(0, windowHeight - computeEdgeControlBottomObstruction() - dockContainer.getHeight());
                            int nextTop = Math.max(0, Math.min(allowedMaxTop, Math.round(startTopMargin + dy)));
                            lp.topMargin = nextTop;
                            dockContainer.setLayoutParams(lp);
                            StreamLayout.RIGHT_Y.write(layoutPrefs, Math.round(nextTop * 100f / fullMaxTop));
                            return true;
                        }
                        return false;
                    case MotionEvent.ACTION_UP:
                    case MotionEvent.ACTION_CANCEL:
                        scheduleEdgeHandleIdleDim();
                        return dragging;
                }
                return false;
            }
        });
    }

    private void applyResponsiveStreamOverlayLayout() {
        if (streamMenuPanel == null || shortcutRail == null) return;
        View decor = getWindow().getDecorView();
        int windowWidth = decor.getWidth();
        int windowHeight = decor.getHeight();
        if (windowWidth <= 0 || windowHeight <= 0) return;
        lastResponsiveOverlayWidth = windowWidth;
        lastResponsiveOverlayHeight = windowHeight;
        lastResponsiveOverlaySmallestWidthDp = getResources().getConfiguration().smallestScreenWidthDp;
        applyTouchLayout(windowWidth, windowHeight);
        updateStreamGestureExclusionRects();

        if (performanceOverlayView != null) {
            // Anchor the card to the visible video frame instead of the window so it never
            // starts inside a letterboxed black bar.
            FrameLayout.LayoutParams statsParams = (FrameLayout.LayoutParams)
                    performanceOverlayView.getLayoutParams();
            statsParams.gravity = android.view.Gravity.TOP | android.view.Gravity.LEFT;
            statsParams.leftMargin = 0;
            statsParams.topMargin = 0;
            statsParams.height = FrameLayout.LayoutParams.WRAP_CONTENT;
            performanceOverlayView.setLayoutParams(statsParams);
            updatePerformanceOverlayGeometry();
        }

        boolean isTablet = getResources().getConfiguration().smallestScreenWidthDp >= 600;
        boolean compactPhoneLandscape = !isTablet && windowHeight < dpToPixels(480);
        int drawerMargin = dpToPixels(compactPhoneLandscape ? 10 : 16);
        int drawerVerticalMargin = compactPhoneLandscape ? dpToPixels(8) : dpToPixels(16);
        int targetDrawerWidth = isTablet
                ? dpToPixels(364)
                : Math.min(dpToPixels(360), Math.round(windowWidth * 0.88f));
        int drawerWidth = Math.min(Math.max(1, windowWidth - drawerMargin * 2), targetDrawerWidth);
        int rightWidth = clampPixels(Math.round(windowWidth * 0.18f),
                dpToPixels(150), dpToPixels(210));
        int verticalMargin = clampPixels(Math.round(windowHeight * 0.02f),
                dpToPixels(6), dpToPixels(24));

        int bottomObstruction = computeEdgeControlBottomObstruction();
        FrameLayout.LayoutParams drawerParams = (FrameLayout.LayoutParams)
                streamMenuPanel.getLayoutParams();
        drawerParams.gravity = android.view.Gravity.LEFT | android.view.Gravity.TOP;
        drawerParams.width = drawerWidth;
        drawerParams.topMargin = drawerVerticalMargin;
        drawerParams.bottomMargin = drawerVerticalMargin + bottomObstruction;
        drawerParams.leftMargin = drawerMargin;
        drawerParams.rightMargin = 0;
        drawerParams.setMarginStart(drawerMargin);
        drawerParams.setMarginEnd(0);
        streamMenuPanel.setLayoutParams(drawerParams);
        streamMenuWindowWidth = windowWidth;
        streamMenuBaseLeftPx = drawerMargin;
        streamMenuDrawerWidthPx = drawerWidth;
        applyStreamMenuOffset(false);

        FrameLayout.LayoutParams rightParams = (FrameLayout.LayoutParams)
                shortcutRail.getLayoutParams();
        rightParams.width = rightWidth;
        rightParams.topMargin = verticalMargin;
        rightParams.bottomMargin = verticalMargin;
        shortcutRail.setLayoutParams(rightParams);

        if (compactPhoneLandscape) {
            streamMenuPanel.setPadding(dpToPixels(12), dpToPixels(10), dpToPixels(12), dpToPixels(10));
        } else {
            streamMenuPanel.setPadding(dpToPixels(16), dpToPixels(16), dpToPixels(16), dpToPixels(14));
        }
        // In phone landscape, collapse the heavy fixed header and footer into a dedicated
        // compact top action row so the 4 category tabs keep 100% of the drawer width.
        if (streamMenuHeaderRow != null) {
            streamMenuHeaderRow.setVisibility(compactPhoneLandscape ? View.GONE : View.VISIBLE);
        }
        if (streamMenuFooter != null) {
            streamMenuFooter.setVisibility(compactPhoneLandscape ? View.GONE : View.VISIBLE);
        }
        if (streamMenuCompactBar != null) {
            streamMenuCompactBar.setVisibility(compactPhoneLandscape ? View.VISIBLE : View.GONE);
        }
        if (streamInputColumnsContainer != null && streamInputLeftCol != null && streamInputRightCol != null) {
            streamInputColumnsContainer.setOrientation(LinearLayout.VERTICAL);
            LinearLayout.LayoutParams leftLp = (LinearLayout.LayoutParams) streamInputLeftCol.getLayoutParams();
            LinearLayout.LayoutParams rightLp = (LinearLayout.LayoutParams) streamInputRightCol.getLayoutParams();
            leftLp.width = LinearLayout.LayoutParams.MATCH_PARENT;
            leftLp.weight = 0f;
            leftLp.setMarginEnd(0);
            rightLp.width = LinearLayout.LayoutParams.MATCH_PARENT;
            rightLp.weight = 0f;
            rightLp.setMarginStart(0);
            streamInputLeftCol.setLayoutParams(leftLp);
            streamInputRightCol.setLayoutParams(rightLp);
        }
        int quickTileHeight = dpToPixels(compactPhoneLandscape ? 54 : 62);
        int quickTilePadTop = dpToPixels(compactPhoneLandscape ? 6 : 8);
        int quickTilePadBottom = dpToPixels(compactPhoneLandscape ? 5 : 7);
        int quickIconSize = dpToPixels(compactPhoneLandscape ? 17 : 19);
        LinearLayout quickGrid = findViewById(R.id.streamMenuQuickGrid);
        if (quickGrid != null && quickGrid.getChildCount() > 0 && quickGrid.getChildAt(0) instanceof LinearLayout) {
            LinearLayout dockRow = (LinearLayout) quickGrid.getChildAt(0);
            for (int i = 0; i < dockRow.getChildCount(); i++) {
                View tile = dockRow.getChildAt(i);
                if (tile instanceof TextView) {
                    TextView tv = (TextView) tile;
                    tv.setMinHeight(quickTileHeight);
                    tv.setIncludeFontPadding(false);
                    tv.setPaddingRelative(dpToPixels(2), quickTilePadTop, dpToPixels(2), quickTilePadBottom);
                    android.graphics.drawable.Drawable[] ds = tv.getCompoundDrawablesRelative();
                    if (ds.length > 1 && ds[1] != null) {
                        ds[1].setBounds(0, 0, quickIconSize, quickIconSize);
                        tv.setCompoundDrawablesRelative(ds[0], ds[1], ds[2], ds[3]);
                    }
                    tv.setCompoundDrawablePadding(dpToPixels(3));
                }
                ViewGroup.LayoutParams tlp = tile.getLayoutParams();
                if (tlp != null && tlp.height != quickTileHeight) {
                    tlp.height = quickTileHeight;
                    tile.setLayoutParams(tlp);
                }
            }
        }
        if (streamMenuExit != null) {
            int exitHeight = dpToPixels(compactPhoneLandscape ? 38 : 44);
            streamMenuExit.setMinimumHeight(exitHeight);
            ViewGroup.LayoutParams elp = streamMenuExit.getLayoutParams();
            if (elp != null && elp.height != exitHeight) {
                elp.height = exitHeight;
                streamMenuExit.setLayoutParams(elp);
            }
        }
        int rightInset = clampPixels(Math.round(rightWidth * 0.05f),
                dpToPixels(6), dpToPixels(12));
        shortcutRail.setPadding(rightInset, dpToPixels(10), rightInset, dpToPixels(8));

        float density = getResources().getDisplayMetrics().density;

        int availableRightHeight = windowHeight - verticalMargin * 2 - dpToPixels(18);
        int childCount = Math.max(1, shortcutRailItems.getChildCount());
        int rowCount = 1 + Math.max(0, (childCount - 1 + 1) / 2);
        int rightItemHeight = clampPixels(
                availableRightHeight / Math.max(1, rowCount) - dpToPixels(6),
                dpToPixels(44), dpToPixels(50));
        float rightWidthDp = rightWidth / density;
        for (int i = 0; i < shortcutRailItems.getChildCount(); i++) {
            View child = shortcutRailItems.getChildAt(i);
            ViewGroup.LayoutParams params = child.getLayoutParams();
            params.height = rightItemHeight;
            child.setLayoutParams(params);
            if (child instanceof TextView) ((TextView) child).setTextSize(rightWidthDp < 175 ? 11f : 13f);
        }
    }

    private int resolveStreamMenuOffsetPx() {
        if (layoutPrefs == null || streamMenuPanel == null) return 0;
        int requested = dpToPixels(StreamLayout.drawerOffsetDp(layoutPrefs));
        int baseLeft = streamMenuBaseLeftPx > 0 ? streamMenuBaseLeftPx : dpToPixels(16);
        int drawerWidth = streamMenuDrawerWidthPx > 0 ? streamMenuDrawerWidthPx
                : streamMenuPanel.getWidth() > 0 ? streamMenuPanel.getWidth() : dpToPixels(340);
        int windowWidth = streamMenuWindowWidth > 0 ? streamMenuWindowWidth
                : getResources().getDisplayMetrics().widthPixels;
        int minimum = -baseLeft;
        int maximum = Math.max(minimum, windowWidth - baseLeft - drawerWidth);
        return Math.max(minimum, Math.min(maximum, requested));
    }

    private void applyStreamMenuOffset(boolean animate) {
        if (streamMenuPanel == null) return;
        int offset = resolveStreamMenuOffsetPx();
        streamMenuPanel.animate().cancel();
        if (streamMenuOpen && animate) {
            streamMenuPanel.animate().translationX(offset).setDuration(140).start();
        } else {
            streamMenuPanel.setTranslationX(offset);
        }
    }

    private void applyRequestedStreamMenuOffset(int offsetDp) {
        if (layoutPrefs == null || streamMenuPanel == null) return;
        StreamLayout.writeDrawerOffsetDp(layoutPrefs, offsetDp);
        streamMenuPanel.animate().cancel();
        streamMenuPanel.setTranslationX(resolveStreamMenuOffsetPx());
    }

    private void updateStreamUiOffsetLabel(int offsetDp) {
        if (streamUiOffsetValue == null) return;
        String text = offsetDp > 0
                ? getString(R.string.stream_ui_offset_right, offsetDp)
                : offsetDp < 0
                        ? getString(R.string.stream_ui_offset_left, -offsetDp)
                        : getString(R.string.stream_ui_offset_center);
        streamUiOffsetValue.setText(text);
        if (streamUiOffsetSlider != null) {
            streamUiOffsetSlider.setContentDescription(getString(R.string.stream_ui_offset_title) + " · " + text);
        }
    }

    private void addStreamUiOffsetRow(LinearLayout card) {
        if (card.getChildCount() > 0) GameStreamBentoUiHelper.addDivider(this, card);
        final int current = layoutPrefs == null ? 0 : StreamLayout.drawerOffsetDp(layoutPrefs);
        LinearLayout block = new LinearLayout(this);
        block.setOrientation(LinearLayout.VERTICAL);
        block.setPadding(dpToPixels(14), dpToPixels(10), dpToPixels(14), dpToPixels(8));

        LinearLayout header = new LinearLayout(this);
        header.setOrientation(LinearLayout.HORIZONTAL);
        header.setGravity(android.view.Gravity.CENTER_VERTICAL);
        TextView title = new TextView(this);
        title.setText(R.string.stream_ui_offset_title);
        title.setTextColor(ContextCompat.getColor(this, R.color.plan_b_stream_text_primary));
        title.setTextSize(13.5f);
        title.setTypeface(android.graphics.Typeface.create("sans-serif-medium", android.graphics.Typeface.NORMAL));
        header.addView(title, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        streamUiOffsetValue = new TextView(this);
        streamUiOffsetValue.setTextColor(0xFFAEE3EC);
        streamUiOffsetValue.setTextSize(12f);
        streamUiOffsetValue.setTypeface(android.graphics.Typeface.create("sans-serif-medium", android.graphics.Typeface.NORMAL));
        header.addView(streamUiOffsetValue, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        block.addView(header, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        TextView summary = new TextView(this);
        summary.setText(R.string.stream_ui_offset_summary);
        summary.setTextColor(0xFF8EA7AB);
        summary.setTextSize(11f);
        summary.setPadding(0, dpToPixels(2), 0, dpToPixels(2));
        block.addView(summary, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        android.widget.SeekBar seek = new android.widget.SeekBar(this);
        seek.setMax(StreamLayout.DRAWER_OFFSET_MAX_DP - StreamLayout.DRAWER_OFFSET_MIN_DP);
        seek.setProgress(current - StreamLayout.DRAWER_OFFSET_MIN_DP);
        seek.setProgressTintList(android.content.res.ColorStateList.valueOf(0xFF8EC5D0));
        seek.setProgressBackgroundTintList(android.content.res.ColorStateList.valueOf(0x33526B70));
        seek.setThumbTintList(android.content.res.ColorStateList.valueOf(0xFFAEE3EC));
        seek.setSplitTrack(false);
        seek.setOnSeekBarChangeListener(new android.widget.SeekBar.OnSeekBarChangeListener() {
            @Override
            public void onProgressChanged(android.widget.SeekBar bar, int progress, boolean fromUser) {
                if (!fromUser) return;
                int offsetDp = StreamLayout.DRAWER_OFFSET_MIN_DP + progress;
                updateStreamUiOffsetLabel(offsetDp);
                applyRequestedStreamMenuOffset(offsetDp);
            }

            @Override
            public void onStartTrackingTouch(android.widget.SeekBar bar) { }

            @Override
            public void onStopTrackingTouch(android.widget.SeekBar bar) { }
        });
        block.addView(seek, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        card.addView(block, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        streamUiOffsetSlider = seek;
        updateStreamUiOffsetLabel(current);
    }

    void onStreamMenuSeekBarKeyAdjusted(android.widget.SeekBar bar, int progress) {
        if (bar == streamUiOffsetSlider) {
            int offsetDp = StreamLayout.DRAWER_OFFSET_MIN_DP + progress;
            updateStreamUiOffsetLabel(offsetDp);
            applyRequestedStreamMenuOffset(offsetDp);
        }
    }

    private static int clampPixels(int value, int minimum, int maximum) {
        return Math.max(minimum, Math.min(maximum, value));
    }

    void openInStreamSettings() {
        setStreamMenuOpen(false, false);
        inStreamSettingsOpen = true;
        suppressDisconnectOnTransientActivity = true;
        updatePipAutoEnter();
        if (connected && !leavingStream) {
            startBackgroundStreamService();
        }
        startActivity(new Intent(this, com.limelight.preferences.StreamSettings.class));
    }

    private void maybeRequestNotificationPermissionInForeground() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU || television) {
            return;
        }
        if (prefConfig == null || !prefConfig.enablePip || !activityResumed
                || inPictureInPicture() || backgroundTransitionRequested
                || leavingStream || isFinishing() || isDestroyed()
                || notificationPermissionPending || micPermissionPending) {
            return;
        }
        if (checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS)
                == PackageManager.PERMISSION_GRANTED) {
            return;
        }
        if (layoutPrefs != null && layoutPrefs.getBoolean(PREF_STREAM_NOTIFICATION_PROMPTED, false)) {
            return;
        }
        if (layoutPrefs != null) {
            layoutPrefs.edit().putBoolean(PREF_STREAM_NOTIFICATION_PROMPTED, true).apply();
        }
        notificationPermissionPending = true;
        updatePipAutoEnter();
        requestPermissions(new String[] { android.Manifest.permission.POST_NOTIFICATIONS },
                REQUEST_POST_NOTIFICATIONS);
    }

    private void stopBackgroundStreamService() {
        int restore = backgroundBitrate.leave();
        if (restore > 0 && connected && conn != null && !leavingStream && activityResumed) {
            conn.setLiveBitrate(restore);
        }
        backgroundSession = null;
        stopService(new Intent(this, com.limelight.piulink.BackgroundStreamService.class));
    }

    private void startBackgroundStreamService() {
        if (backgroundSession != null || leavingStream) return;
        backgroundSession = java.util.UUID.randomUUID().toString();
        // Never call requestPermissions() here: startBackgroundStreamService() runs when
        // entering Picture-in-Picture, where launching GrantPermissionsActivity traps the
        // system permission dialog inside the tiny pinned PiP window.
        SharedPreferences preferences = android.preference.PreferenceManager
                .getDefaultSharedPreferences(this);
        int minutes;
        try { minutes = Integer.parseInt(preferences.getString("list_background_timeout", "15")); }
        catch (NumberFormatException exception) { minutes = 15; }
        Intent service = new Intent(this, com.limelight.piulink.BackgroundStreamService.class)
                .putExtra(com.limelight.piulink.BackgroundStreamService.EXTRA_SESSION, backgroundSession)
                .putExtra(com.limelight.piulink.BackgroundStreamService.EXTRA_TIMEOUT_MINUTES,
                        minutes);
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) startForegroundService(service);
            else startService(service);
            if (connected && conn != null && conn.supportsPiuLinkControl()) {
                int current = conn.getAppliedLiveBitrate();
                if (current <= 0) current = manualStreamBitrateKbps > 0 ? manualStreamBitrateKbps
                        : lastRequestedNetworkBitrate > 0 ? lastRequestedNetworkBitrate : prefConfig.bitrate;
                if (current > 0) conn.setLiveBitrate(backgroundBitrate.enter(current));
            }
        } catch (IllegalStateException | SecurityException unavailable) {
            backgroundSession = null;
            Toast.makeText(this, R.string.background_stream_unavailable, Toast.LENGTH_SHORT).show();
        }
    }

    private void onLiveCaptureChanged(int width, int height) {
        if (width > 0 && height > 0) {
            lastCaptureWidth = width;
            lastCaptureHeight = height;
            float fit = Math.min(prefConfig.width / (float)width, prefConfig.height / (float)height);
            captureFractionX = width * fit / prefConfig.width;
            captureFractionY = height * fit / prefConfig.height;
        }
        viewport.captureChanged();
        applyViewport();
        if (inputHints != null) inputHints.resetViewportPoll();
    }

    @Override
    public void onFirstVideoFrameRendered() {
        runOnUiThread(() -> {
            firstVideoFrameRendered = true;
            if (spinner != null) {
                spinner.dismiss();
                spinner = null;
            }
            showFirstTimeStreamOnboarding();
        });
    }

    @Override
    public void onVideoSizeRendered(int width, int height) {
        runOnUiThread(() -> {
            if (isFinishing() || isDestroyed() || width <= 0 || height <= 0 ||
                    (prefConfig.width == width && prefConfig.height == height)) return;
            applyVideoModeOnUi(width, height, prefConfig.fps);
        });
    }

    private void applyVideoModeOnUi(int width, int height, int fps) {
        applyVideoModeOnUi(width, height, fps, lastCaptureWidth, lastCaptureHeight);
    }

    private void applyVideoModeOnUi(int width, int height, int fps, int captureWidth, int captureHeight) {
        if (isFinishing() || isDestroyed() || width <= 0 || height <= 0) return;
        if (prefConfig.width != width || prefConfig.height != height) {
            boolean orientationChanged = PreferenceConfiguration.usePortraitStream(prefConfig.width, prefConfig.height, television)
                    != PreferenceConfiguration.usePortraitStream(width, height, television);
            prefConfig.width = width;
            prefConfig.height = height;
            if (orientationChanged) setPreferredOrientationForCurrentDisplay();
            if (prefConfig.stretchVideo) streamView.getHolder().setFixedSize(width, height);
            else {
                streamView.getHolder().setSizeFromLayout();
                streamView.setDesiredAspectRatio(width / (double)height);
            }
        }
        int effectiveFps = fps > 0 ? fps : prefConfig.fps;
        if (prefConfig.fps != effectiveFps) applyLiveFrameRate(effectiveFps);
        onLiveCaptureChanged(captureWidth, captureHeight);
        updateAutoBitrateForVideoMode(width, height, effectiveFps);
        scheduleInviteBitrateRestore();
    }

    private void applyLiveFrameRate(int fps) {
        prefConfig.fps = fps;
        if (decoderRenderer != null) decoderRenderer.setLiveFrameRate(fps);
        Surface surface = (streamView != null && streamView.getHolder() != null)
                ? streamView.getHolder().getSurface() : null;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R && surface != null && surface.isValid())
            surface.setFrameRate(fps, Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE);
    }

    private void animatePointerPan(boolean local) {
        if (streamView.getTranslationX() == viewport.x && streamView.getTranslationY() == viewport.y) return;
        panResponseMs = local ? 24f : 70f;
        if (panFrameTime == 0) {
            panFrameTime = System.nanoTime();
            streamView.postOnAnimation(panFrame);
        }
    }

    void updatePointerTracking() {
        if (inputHints != null && UiHelper.isTouchscreenClient(this)) inputHints.trackViewport(
                softwareKeyboardVisible || pcKeyboardVisible(),
                viewport.isZoomed() || (touchCursorAck && !touchPointerKnown));
    }

    private void onLocalMouseButton(byte button) {
        if (button == MouseButtonPacket.BUTTON_MIDDLE) {
            setScrollCursorActive(!scrollCursorActive);
        } else if (button == MouseButtonPacket.BUTTON_LEFT || button == MouseButtonPacket.BUTTON_RIGHT) {
            setScrollCursorActive(false);
        }
    }

    private void setScrollCursorActive(boolean active) {
        if (scrollCursorActive == active) return;
        scrollCursorActive = active;
        if (active && touchPointerKnown) {
            scrollAnchorX = touchPointerX;
            scrollAnchorY = touchPointerY;
        } else {
            scrollAnchorX = Float.NaN;
            scrollAnchorY = Float.NaN;
        }
        refreshTouchCursorImage();
    }

    private int displayedCursorShape() {
        if (!scrollCursorActive) return hostCursorShape;
        if (!touchPointerKnown || Float.isNaN(scrollAnchorX) || Float.isNaN(scrollAnchorY)) {
            return SHAPE_SCROLL;
        }
        float dy = touchPointerY - scrollAnchorY;
        float threshold = 0.015f;
        if (dy < -threshold) return SHAPE_SCROLL_UP;
        if (dy > threshold) return SHAPE_SCROLL_DOWN;
        return SHAPE_SCROLL;
    }

    void refreshTouchCursorImage() {
        if (touchCursor == null) return;
        int shape = displayedCursorShape();
        if (shape != touchCursorShape) {
            touchCursorShape = shape;
            if (shape == 0) {
                touchCursor.setImageResource(R.drawable.ic_touchpad_pointer);
            } else if (shape == 13) {
                touchCursor.setVisibility(View.GONE);
                return;
            } else {
                touchCursor.setImageDrawable(createTouchCursorDrawable(shape));
            }
            touchCursor.invalidate();
        }
        if (shape == 13) {
            touchCursor.setVisibility(View.GONE);
            return;
        }
        if (touchCursorActive && touchPointerKnown) {
            drawTouchPointer();
        }
    }

    private void updateScrollCursorShape() {
        if (scrollCursorActive && touchCursor != null && displayedCursorShape() != touchCursorShape) {
            refreshTouchCursorImage();
        }
    }

    void resetScrollCursorState() {
        scrollCursorActive = false;
        scrollAnchorX = Float.NaN;
        scrollAnchorY = Float.NaN;
        touchCursorShape = -1;
    }

    private void drawTouchPointer() {
        if (gameLookMode) {
            if (touchCursor != null) touchCursor.setVisibility(View.GONE);
            return;
        }
        if (touchCursor == null || !touchCursorActive || !touchPointerKnown) return;
        int shape = displayedCursorShape();
        if (shape == 13) {
            touchCursor.setVisibility(View.GONE);
            return;
        }
        float px = streamView.getX() + streamView.getWidth() * streamView.getScaleX() * touchPointerX;
        float py = streamView.getY() + streamView.getHeight() * streamView.getScaleY() * touchPointerY;
        float sx = touchCursor.getScaleX();
        float sy = touchCursor.getScaleY();
        if (shape == 2) {
            // Align the pointing-hand fingertip (8.5, 2.0 on 24x24 canvas) with the pointer hotspot.
            px -= (touchCursor.getWidth() * sx) * (8.5f / 24f);
            py -= (touchCursor.getHeight() * sy) * (2.0f / 24f);
        } else if (shape != 0) {
            px -= (touchCursor.getWidth() * sx) * 0.5f;
            py -= (touchCursor.getHeight() * sy) * 0.5f;
        }
        touchCursor.setX(px);
        touchCursor.setY(py);
        touchCursor.setVisibility(View.VISIBLE);
    }

    void applyHostCursorShape(int shape) {
        if (shape < 0) shape = 0;
        if (shape == hostCursorShape) return;
        hostCursorShape = shape;
        LimeLog.info("PiuLink cursor shape changed: " + shape);
        if (inputCaptureProvider != null) {
            inputCaptureProvider.setCursorShape(shape);
        }
        refreshTouchCursorImage();
    }

    private android.graphics.drawable.Drawable createTouchCursorDrawable(final int shape) {
        return new android.graphics.drawable.Drawable() {
            private final android.graphics.Paint fillPaint = new android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG);
            private final android.graphics.Paint strokePaint = new android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG);
            private final android.graphics.Paint detailPaint = new android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG);
            private final android.graphics.Path path = new android.graphics.Path();
            {
                fillPaint.setColor(0xFFFFFFFF);
                fillPaint.setStyle(android.graphics.Paint.Style.FILL);
                strokePaint.setColor(0xFF1A1D22);
                strokePaint.setStyle(android.graphics.Paint.Style.STROKE);
                strokePaint.setStrokeCap(android.graphics.Paint.Cap.ROUND);
                strokePaint.setStrokeJoin(android.graphics.Paint.Join.ROUND);
                detailPaint.setColor(0xFF1A1D22);
                detailPaint.setStyle(android.graphics.Paint.Style.STROKE);
                detailPaint.setStrokeCap(android.graphics.Paint.Cap.ROUND);
                detailPaint.setStrokeJoin(android.graphics.Paint.Join.ROUND);
            }

            private void drawFilledAndStroked(android.graphics.Canvas c, android.graphics.Path p) {
                c.drawPath(p, fillPaint);
                c.drawPath(p, strokePaint);
            }

            private void buildDoubleArrowPath(android.graphics.Path p, float halfLen, float shaftHalf, float headLen, float headHalf) {
                p.reset();
                float neck = halfLen - headLen;
                p.moveTo(0f, -halfLen);
                p.lineTo(headHalf, -neck);
                p.lineTo(shaftHalf, -neck);
                p.lineTo(shaftHalf, neck);
                p.lineTo(headHalf, neck);
                p.lineTo(0f, halfLen);
                p.lineTo(-headHalf, neck);
                p.lineTo(-shaftHalf, neck);
                p.lineTo(-shaftHalf, -neck);
                p.lineTo(-headHalf, -neck);
                p.close();
            }

            private void drawRotatedDoubleArrow(android.graphics.Canvas c, float deg) {
                c.save();
                c.translate(12f, 12f);
                c.rotate(deg);
                buildDoubleArrowPath(path, 9.8f, 1.35f, 4.0f, 3.6f);
                drawFilledAndStroked(c, path);
                c.restore();
            }

            private void drawPointingHand(android.graphics.Canvas c) {
                // Crisp OS-style pointing hand silhouette on 24x24 grid; fingertip hotspot at (8.5, 2.0).
                path.reset();
                // Index finger (left side up to rounded tip, then right side down)
                path.moveTo(7.1f, 12.2f);
                path.lineTo(7.1f, 3.4f);
                path.cubicTo(7.1f, 1.9f, 9.9f, 1.9f, 9.9f, 3.4f);
                path.lineTo(9.9f, 9.6f);
                // Middle finger hump
                path.cubicTo(10.3f, 8.6f, 12.6f, 8.6f, 12.8f, 9.8f);
                path.lineTo(12.8f, 10.6f);
                // Ring finger hump
                path.cubicTo(13.2f, 9.5f, 15.5f, 9.6f, 15.7f, 10.9f);
                path.lineTo(15.7f, 11.7f);
                // Pinky finger hump
                path.cubicTo(16.2f, 10.8f, 18.2f, 11.1f, 18.2f, 12.5f);
                // Right palm down to wrist
                path.lineTo(18.2f, 16.0f);
                path.cubicTo(18.2f, 19.2f, 16.4f, 21.5f, 13.4f, 21.5f);
                path.lineTo(9.6f, 21.5f);
                path.cubicTo(7.5f, 21.5f, 6.2f, 20.0f, 5.2f, 18.0f);
                // Thumb sticking out to left-up
                path.lineTo(3.2f, 14.2f);
                path.cubicTo(2.4f, 12.7f, 4.3f, 11.4f, 5.5f, 12.6f);
                path.lineTo(7.1f, 14.0f);
                path.close();
                drawFilledAndStroked(c, path);
                // Subtle finger separation creases
                detailPaint.setStrokeWidth(1.05f);
                c.drawLine(10.0f, 11.2f, 10.0f, 14.2f, detailPaint);
                c.drawLine(12.8f, 11.7f, 12.8f, 14.5f, detailPaint);
                c.drawLine(15.6f, 12.6f, 15.6f, 14.9f, detailPaint);
            }

            private void drawIBeam(android.graphics.Canvas c) {
                path.reset();
                // Classic serif I-beam silhouette
                path.moveTo(8.0f, 3.0f);
                path.lineTo(16.0f, 3.0f);
                path.lineTo(16.0f, 5.1f);
                path.lineTo(13.1f, 5.6f);
                path.lineTo(13.1f, 18.4f);
                path.lineTo(16.0f, 18.9f);
                path.lineTo(16.0f, 21.0f);
                path.lineTo(8.0f, 21.0f);
                path.lineTo(8.0f, 18.9f);
                path.lineTo(10.9f, 18.4f);
                path.lineTo(10.9f, 5.6f);
                path.lineTo(8.0f, 5.1f);
                path.close();
                drawFilledAndStroked(c, path);
            }

            private void drawFourWayMove(android.graphics.Canvas c) {
                float o = 9.8f, n = 6.2f, s = 1.35f, h = 3.2f;
                path.reset();
                path.moveTo(12f, 12f - o);
                path.lineTo(12f + h, 12f - n);
                path.lineTo(12f + s, 12f - n);
                path.lineTo(12f + s, 12f - s);
                path.lineTo(12f + n, 12f - s);
                path.lineTo(12f + n, 12f - h);
                path.lineTo(12f + o, 12f);
                path.lineTo(12f + n, 12f + h);
                path.lineTo(12f + n, 12f + s);
                path.lineTo(12f + s, 12f + s);
                path.lineTo(12f + s, 12f + n);
                path.lineTo(12f + h, 12f + n);
                path.lineTo(12f, 12f + o);
                path.lineTo(12f - h, 12f + n);
                path.lineTo(12f - s, 12f + n);
                path.lineTo(12f - s, 12f + s);
                path.lineTo(12f - n, 12f + s);
                path.lineTo(12f - n, 12f + h);
                path.lineTo(12f - o, 12f);
                path.lineTo(12f - n, 12f - h);
                path.lineTo(12f - n, 12f - s);
                path.lineTo(12f - s, 12f - s);
                path.lineTo(12f - s, 12f - n);
                path.lineTo(12f - h, 12f - n);
                path.close();
                drawFilledAndStroked(c, path);
            }

            private void drawScrollCursor(android.graphics.Canvas c) {
                path.reset();
                path.moveTo(12f, 2.4f);
                path.lineTo(17.2f, 8.8f);
                path.lineTo(14.0f, 8.8f);
                path.lineTo(14.0f, 9.8f);
                path.lineTo(10.0f, 9.8f);
                path.lineTo(10.0f, 8.8f);
                path.lineTo(6.8f, 8.8f);
                path.close();
                drawFilledAndStroked(c, path);

                path.reset();
                path.moveTo(12f, 21.6f);
                path.lineTo(6.8f, 15.2f);
                path.lineTo(10.0f, 15.2f);
                path.lineTo(10.0f, 14.2f);
                path.lineTo(14.0f, 14.2f);
                path.lineTo(14.0f, 15.2f);
                path.lineTo(17.2f, 15.2f);
                path.close();
                drawFilledAndStroked(c, path);

                c.drawCircle(12f, 12f, 2.2f, fillPaint);
                c.drawCircle(12f, 12f, 2.2f, strokePaint);
            }

            private void drawScrollUpCursor(android.graphics.Canvas c) {
                path.reset();
                path.moveTo(12f, 3.0f);
                path.lineTo(17.6f, 10.2f);
                path.lineTo(14.2f, 10.2f);
                path.lineTo(14.2f, 20.5f);
                path.lineTo(9.8f, 20.5f);
                path.lineTo(9.8f, 10.2f);
                path.lineTo(6.4f, 10.2f);
                path.close();
                drawFilledAndStroked(c, path);
            }

            private void drawScrollDownCursor(android.graphics.Canvas c) {
                path.reset();
                path.moveTo(12f, 21.0f);
                path.lineTo(6.4f, 13.8f);
                path.lineTo(9.8f, 13.8f);
                path.lineTo(9.8f, 3.5f);
                path.lineTo(14.2f, 3.5f);
                path.lineTo(14.2f, 13.8f);
                path.lineTo(17.6f, 13.8f);
                path.close();
                drawFilledAndStroked(c, path);
            }

            @Override
            public void draw(android.graphics.Canvas canvas) {
                android.graphics.Rect b = getBounds();
                float w = b.width(), h = b.height();
                if (w <= 0f || h <= 0f) return;
                float scale = Math.min(w, h) / 24f;
                canvas.save();
                canvas.translate((w - 24f * scale) * 0.5f, (h - 24f * scale) * 0.5f);
                canvas.scale(scale, scale);
                strokePaint.setStrokeWidth(1.35f);
                switch (shape) {
                    case 1: // I-beam
                        drawIBeam(canvas);
                        break;
                    case 2: // Pointing hand
                        drawPointingHand(canvas);
                        break;
                    case 3: // SizeNS
                        drawRotatedDoubleArrow(canvas, 0f);
                        break;
                    case 4: // SizeWE
                        drawRotatedDoubleArrow(canvas, 90f);
                        break;
                    case 5: // SizeNWSE
                        drawRotatedDoubleArrow(canvas, -45f);
                        break;
                    case 6: // SizeNESW
                        drawRotatedDoubleArrow(canvas, 45f);
                        break;
                    case 7: // SizeAll / Move
                        drawFourWayMove(canvas);
                        break;
                    case 8:
                    case 9: // Wait
                        canvas.drawCircle(12f, 12f, 7.6f, fillPaint);
                        canvas.drawCircle(12f, 12f, 7.6f, strokePaint);
                        detailPaint.setStrokeWidth(1.6f);
                        canvas.drawLine(12f, 12f, 12f, 7.2f, detailPaint);
                        canvas.drawLine(12f, 12f, 15.6f, 13.6f, detailPaint);
                        break;
                    case 10: // Crosshair
                        strokePaint.setStrokeWidth(3.2f);
                        canvas.drawLine(12f, 3.0f, 12f, 9.2f, strokePaint);
                        canvas.drawLine(12f, 14.8f, 12f, 21.0f, strokePaint);
                        canvas.drawLine(3.0f, 12f, 9.2f, 12f, strokePaint);
                        canvas.drawLine(14.8f, 12f, 21.0f, 12f, strokePaint);
                        detailPaint.setColor(0xFFFFFFFF);
                        detailPaint.setStrokeWidth(1.5f);
                        canvas.drawLine(12f, 3.0f, 12f, 9.2f, detailPaint);
                        canvas.drawLine(12f, 14.8f, 12f, 21.0f, detailPaint);
                        canvas.drawLine(3.0f, 12f, 9.2f, 12f, detailPaint);
                        canvas.drawLine(14.8f, 12f, 21.0f, 12f, detailPaint);
                        detailPaint.setColor(0xFF1A1D22);
                        canvas.drawCircle(12f, 12f, 1.3f, fillPaint);
                        canvas.drawCircle(12f, 12f, 1.3f, strokePaint);
                        break;
                    case 11: // No / Forbidden
                        canvas.drawCircle(12f, 12f, 7.8f, fillPaint);
                        strokePaint.setStrokeWidth(1.4f);
                        canvas.drawCircle(12f, 12f, 7.8f, strokePaint);
                        detailPaint.setColor(0xFFD93025);
                        detailPaint.setStrokeWidth(2.1f);
                        canvas.drawCircle(12f, 12f, 6.1f, detailPaint);
                        canvas.drawLine(7.7f, 7.7f, 16.3f, 16.3f, detailPaint);
                        detailPaint.setColor(0xFF1A1D22);
                        break;
                    case 12: // Help
                        canvas.drawCircle(12f, 12f, 7.6f, fillPaint);
                        canvas.drawCircle(12f, 12f, 7.6f, strokePaint);
                        detailPaint.setStrokeWidth(1.65f);
                        path.reset();
                        path.moveTo(9.8f, 9.8f);
                        path.cubicTo(9.8f, 7.7f, 14.2f, 7.7f, 14.2f, 9.9f);
                        path.cubicTo(14.2f, 11.4f, 12.0f, 11.7f, 12.0f, 13.4f);
                        canvas.drawPath(path, detailPaint);
                        canvas.drawCircle(12.0f, 16.3f, 0.95f, detailPaint);
                        break;
                    case SHAPE_SCROLL: // Vertical scroll (middle-click autoscroll)
                        drawScrollCursor(canvas);
                        break;
                    case SHAPE_SCROLL_UP:
                        drawScrollUpCursor(canvas);
                        break;
                    case SHAPE_SCROLL_DOWN:
                        drawScrollDownCursor(canvas);
                        break;
                    default:
                        drawIBeam(canvas);
                        break;
                }
                canvas.restore();
            }

            @Override public int getIntrinsicWidth() { return Math.round(24f * getResources().getDisplayMetrics().density); }
            @Override public int getIntrinsicHeight() { return Math.round(24f * getResources().getDisplayMetrics().density); }
            @Override public void setAlpha(int alpha) { fillPaint.setAlpha(alpha); strokePaint.setAlpha(alpha); detailPaint.setAlpha(alpha); }
            @Override public void setColorFilter(android.graphics.ColorFilter cf) { fillPaint.setColorFilter(cf); strokePaint.setColorFilter(cf); detailPaint.setColorFilter(cf); }
            @Override public int getOpacity() { return android.graphics.PixelFormat.TRANSLUCENT; }
        };
    }

    private void updateGestureHint(MotionEvent event) {
        if (gestureHintView == null || prefConfig == null) return;
        int action = event.getActionMasked();
        switch (action) {
            case MotionEvent.ACTION_DOWN:
                gestureHintHandler.removeCallbacks(gestureLongPressRunnable);
                gestureHintHandler.removeCallbacks(gestureHintHideRunnable);
                hideGestureHint();
                gestureFingerDown = true;
                gestureLongPressTriggered = false;
                gestureMultiTouchActive = false;
                twoFingerScrollTracking = false;
                twoFingerScrollShown = false;
                if (event.getPointerCount() == 1 && isFingerPointer(event, 0)
                        && prefConfig.touchscreenTrackpad) {
                    gestureDownX = event.getX(0);
                    gestureDownY = event.getY(0);
                    gestureHintHandler.postDelayed(gestureLongPressRunnable,
                            TRACKPAD_DRAG_HINT_DELAY_MS);
                }
                break;
            case MotionEvent.ACTION_POINTER_DOWN:
                if (gestureFingerDown) {
                    gestureMultiTouchActive = true;
                    gestureLongPressTriggered = false;
                    gestureHintHandler.removeCallbacks(gestureLongPressRunnable);
                    if (gestureHintMode == GESTURE_HINT_DRAG) hideGestureHint();
                    if (event.getPointerCount() == 2 && isFingerPointer(event, 0)
                            && isFingerPointer(event, 1)) {
                        startTwoFingerScrollTracking(event);
                    }
                }
                break;
            case MotionEvent.ACTION_MOVE:
                if (gestureFingerDown && !gestureMultiTouchActive && !gestureLongPressTriggered) {
                    float dx = event.getX(0) - gestureDownX;
                    float dy = event.getY(0) - gestureDownY;
                    int slop = ViewConfiguration.get(this).getScaledTouchSlop();
                    if (Math.hypot(dx, dy) > Math.max(20f, slop * 2f)) {
                        gestureHintHandler.removeCallbacks(gestureLongPressRunnable);
                    }
                }
                if (twoFingerScrollTracking) updateTwoFingerScrollTracking(event);
                break;
            case MotionEvent.ACTION_POINTER_UP:
                if (twoFingerScrollTracking) {
                    twoFingerScrollTracking = false;
                    if (twoFingerScrollShown) scheduleGestureHintHide(320);
                }
                break;
            case MotionEvent.ACTION_UP:
            case MotionEvent.ACTION_CANCEL:
                gestureHintHandler.removeCallbacks(gestureLongPressRunnable);
                boolean hadDragHint = gestureLongPressTriggered || gestureHintMode == GESTURE_HINT_DRAG;
                boolean hadScrollHint = twoFingerScrollShown || gestureHintMode == GESTURE_HINT_SCROLL;
                gestureFingerDown = false;
                gestureLongPressTriggered = false;
                gestureMultiTouchActive = false;
                twoFingerScrollTracking = false;
                twoFingerScrollShown = false;
                if (hadDragHint || hadScrollHint) scheduleGestureHintHide(360);
                break;
        }
    }

    private static boolean isFingerPointer(MotionEvent event, int index) {
        return index < event.getPointerCount()
                && event.getToolType(index) == MotionEvent.TOOL_TYPE_FINGER;
    }

    private void onGestureLongPress() {
        if (!gestureFingerDown || gestureMultiTouchActive || isHidingOverlays
                || streamMenuOpen || shortcutRailOpen
                || prefConfig == null || !prefConfig.touchscreenTrackpad) return;
        gestureLongPressTriggered = true;
        showGestureHint(GESTURE_HINT_DRAG);
    }

    private void startTwoFingerScrollTracking(MotionEvent event) {
        twoFingerScrollTracking = true;
        twoFingerScrollShown = false;
        twoFingerStartX = (event.getX(0) + event.getX(1)) * 0.5f;
        twoFingerStartY = (event.getY(0) + event.getY(1)) * 0.5f;
        twoFingerStartSpan = (float) Math.hypot(event.getX(1) - event.getX(0),
                event.getY(1) - event.getY(0));
    }

    private void updateTwoFingerScrollTracking(MotionEvent event) {
        if (event.getPointerCount() < 2) return;
        float midX = (event.getX(0) + event.getX(1)) * 0.5f;
        float midY = (event.getY(0) + event.getY(1)) * 0.5f;
        float span = (float) Math.hypot(event.getX(1) - event.getX(0),
                event.getY(1) - event.getY(0));
        if (twoFingerScrollShown) return;
        float dx = midX - twoFingerStartX;
        float dy = midY - twoFingerStartY;
        float travel = (float) Math.hypot(dx, dy);
        float spanChange = Math.abs(span - twoFingerStartSpan);
        int slop = ViewConfiguration.get(this).getScaledTouchSlop();
        if (travel < slop && spanChange < slop) return;
        int kind = MoonBridge.rustPinchClassify(spanChange, travel, slop);
        if (kind != 1) return;
        if (!prefConfig.touchscreenTrackpad && viewport.isZoomed()) return;
        if (Math.abs(dy) < slop * 0.6f || Math.abs(dy) <= Math.abs(dx)) return;
        twoFingerScrollShown = true;
        showGestureHint(GESTURE_HINT_SCROLL);
    }

    private void showGestureHint(int mode) {
        if (gestureHintView == null || isHidingOverlays || streamMenuOpen || shortcutRailOpen) return;
        if (mode == GESTURE_HINT_DRAG && (prefConfig == null || !prefConfig.touchscreenTrackpad)) return;
        gestureHintHandler.removeCallbacks(gestureHintHideRunnable);
        gestureHintMode = mode;
        gestureHintView.animate().cancel();
        gestureHintView.setText(mode == GESTURE_HINT_DRAG
                ? R.string.stream_gesture_drag_hint
                : R.string.stream_gesture_scroll_hint);
        gestureHintView.setVisibility(View.VISIBLE);
        gestureHintView.setAlpha(0f);
        gestureHintView.bringToFront();
        positionGestureHint();
        gestureHintView.animate().alpha(1f).setDuration(90).start();
    }

    private void positionGestureHint() {
        if (gestureHintView == null || streamView == null) return;
        int margin = dpToPixels(10);
        float x = streamView.getLeft() + margin;
        float y = streamView.getTop() + margin;
        if (performanceOverlayView != null && performanceOverlayView.getVisibility() == View.VISIBLE
                && performanceOverlayView.getHeight() > 0) {
            y += performanceOverlayView.getHeight() + dpToPixels(4);
        }
        gestureHintView.setX(Math.max(0f, x));
        gestureHintView.setY(Math.max(0f, y));
    }

    private void scheduleGestureHintHide(long delayMs) {
        gestureHintHandler.removeCallbacks(gestureHintHideRunnable);
        gestureHintHandler.postDelayed(gestureHintHideRunnable, delayMs);
    }

    private void hideGestureHint() {
        gestureHintHandler.removeCallbacks(gestureHintHideRunnable);
        gestureHintMode = GESTURE_HINT_NONE;
        if (gestureHintView != null) {
            gestureHintView.animate().cancel();
            gestureHintView.setVisibility(View.GONE);
        }
    }

    private void cancelGestureHint() {
        gestureHintHandler.removeCallbacks(gestureLongPressRunnable);
        gestureFingerDown = false;
        gestureLongPressTriggered = false;
        gestureMultiTouchActive = false;
        twoFingerScrollTracking = false;
        twoFingerScrollShown = false;
        hideGestureHint();
    }

    void hideTouchPointer() {
        touchCursorActive = false;
        touchPointerKnown = false;
        if (touchCursor != null) touchCursor.setVisibility(View.GONE);
    }

    private void moveTouchPointer(int dx, int dy) {
        if (!touchCursorAck) {
            int width = streamView.getWidth();
            int height = streamView.getHeight();
            boolean asPosition = prefConfig.absoluteMouseMode && width > 0 && height > 0;
            viewportRelative(dx, dy, asPosition);
            if (asPosition) {
                conn.sendMouseMoveAsMousePosition((short)dx, (short)dy, (short)REFERENCE_HORIZ_RES, (short)REFERENCE_VERT_RES);
            } else {
                conn.sendMouseMove((short)dx, (short)dy);
            }
            return;
        }
        if (!touchCursorActive) { touchCursorActive = true; inputCaptureProvider.hideCursor(); }
        if (!touchPointerKnown) {
            touchPointerX = touchPointerY = .5f;
            touchPointerKnown = true;
            if (scrollCursorActive && Float.isNaN(scrollAnchorY)) {
                scrollAnchorX = touchPointerX;
                scrollAnchorY = touchPointerY;
            }
            updatePointerTracking();
        }
        touchPointerX = Math.max((1f-captureFractionX)/2, Math.min((1f+captureFractionX)/2, touchPointerX + dx/(float)REFERENCE_HORIZ_RES));
        touchPointerY = Math.max((1f-captureFractionY)/2, Math.min((1f+captureFractionY)/2, touchPointerY + dy/(float)REFERENCE_VERT_RES));
        updateScrollCursorShape();
        drawTouchPointer();
        conn.sendMousePosition((short)Math.round(touchPointerX * 32766), (short)Math.round(touchPointerY * 32766), (short)32767, (short)32767);
        if (viewport.isZoomed() && !pinching) {
            lastLocalViewportMotion = android.os.SystemClock.uptimeMillis();
            viewport.position(touchPointerX, touchPointerY, false);
            animatePointerPan(true);
        }
    }

    private void viewportRelative(int dx, int dy, boolean relativeToView) {
        if (!viewport.isZoomed() || pinching) return;
        int width = relativeToView ? streamView.getWidth() : prefConfig.width;
        int height = relativeToView ? streamView.getHeight() : prefConfig.height;
        if (width > 0 && height > 0 && viewport.movePointer(dx / (float)width, dy / (float)height)) {
            lastLocalViewportMotion = android.os.SystemClock.uptimeMillis();
            animatePointerPan(true);
        }
    }

    private void viewportAbsolute(int x, int y) {
        if (!viewport.isZoomed() || pinching || streamView.getWidth() == 0 || streamView.getHeight() == 0) return;
        viewport.position(x / (float)streamView.getWidth(), y / (float)streamView.getHeight(), false);
        lastLocalViewportMotion = android.os.SystemClock.uptimeMillis();
        animatePointerPan(true);
    }

    private void applyViewport() {
        if (panFrameTime != 0) {
            streamView.removeCallbacks(panFrame);
            panFrameTime = 0;
        }
        streamView.setPivotX(0f);
        streamView.setPivotY(0f);
        streamView.setScaleX(viewport.scale);
        streamView.setScaleY(viewport.scale);
        streamView.setTranslationX(viewport.x);
        streamView.setTranslationY(viewport.y);
        drawTouchPointer();
        if (inputHints != null) updatePointerTracking();
    }

    private void initializeTouchContexts() {
        for (int i = 0; i < touchContextMap.length; i++) {
            RelativeTouchContext.ButtonListener buttonListener = button -> onLocalMouseButton(button);
            touchContextMap[i] = prefConfig.touchscreenTrackpad
                    ? new RelativeTouchContext(conn, i, REFERENCE_HORIZ_RES, REFERENCE_VERT_RES,
                            streamView, prefConfig, this::onRemoteTap, this::moveTouchPointer, buttonListener)
                    : new AbsoluteTouchContext(conn, i, streamView, this::onRemoteTap, this::viewportAbsolute, buttonListener);
        }
    }

    private void cancelActiveTouches() {
        cancelGestureHint();
        resetGameLookTouch();
        for (TouchContext context : touchContextMap) {
            if (context == null) continue;
            context.cancelTouch();
            context.setPointerCount(0);
        }
        if (inputHints != null) inputHints.cancelTap();
    }

    private void resetGameLookTouch() {
        gameLookPointerId = MotionEvent.INVALID_POINTER_ID;
        gameLookAccumX = 0f;
        gameLookAccumY = 0f;
    }

    private void setVirtualGamepadEnabled(boolean enabled) {
        setVirtualGamepadEnabled(enabled, true);
    }

    private void setVirtualGamepadEnabled(boolean enabled, boolean showToast) {
        boolean wasEnabled = prefConfig.onscreenController;
        if (enabled) {
            virtualControlsMode = VIRTUAL_CONTROLS_MODE_GAMEPAD;
            persistVirtualControlsMode();
            if (virtualKeyOverlay != null && virtualKeyOverlay.isEnabled()) {
                virtualKeyOverlay.setEnabled(false);
            }
        }
        prefConfig.onscreenController = enabled;
        com.limelight.preferences.HostStreamPreferences.putBoolean(
                this, currentHostUuid(), "checkbox_show_onscreen_controls", enabled);
        if (enabled) {
            if (virtualController == null && streamView != null && streamView.getParent() instanceof FrameLayout) {
                virtualController = new VirtualController(controllerHandler,
                        (FrameLayout) streamView.getParent(),
                        this);
                virtualController.setLayoutSavedListener(() ->
                        persistActiveVirtualPresetData(VirtualControlPresetStore.Kind.GAMEPAD));
                virtualController.setRightStickMouseLook(prefConfig.oscRightStickMouseLook);
                virtualController.setMouseLookListener((dx, dy) -> {
                    if (conn != null) {
                        conn.sendMouseMove(dx, dy);
                    }
                });
            }
            if (virtualController != null) {
                int barHeight = (bottomShortcutBar != null && bottomShortcutBar.getVisibility() == View.VISIBLE)
                        ? bottomShortcutBar.getHeight() : 0;
                virtualController.setBottomSafeClearance(barHeight);
                virtualController.refreshLayout();
                virtualController.show();
            }
            if (showToast) {
                showStreamToast(getString(R.string.stream_toast_gamepad_on));
            }
        } else {
            if (virtualController != null) {
                virtualController.exitConfigurationMode();
                virtualController.hide();
            }
            if (showToast && wasEnabled) {
                showStreamToast(getString(R.string.stream_toast_gamepad_off));
            }
        }
        updateStreamMenuSettingStates();
        refreshRightDock();
    }

    private boolean isVirtualControlsEnabled() {
        return prefConfig.onscreenController
                || (virtualKeyOverlay != null && virtualKeyOverlay.isEnabled());
    }

    private void persistVirtualControlsMode() {
        if (virtualControlsMode == null) return;
        String hostUuid = currentHostUuid();
        if (hostUuid != null && !hostUuid.trim().isEmpty()) {
            com.limelight.preferences.HostStreamPreferences.putString(
                    this, hostUuid, PREF_VIRTUAL_CONTROLS_MODE, virtualControlsMode);
        } else if (layoutPrefs != null) {
            layoutPrefs.edit().putString(PREF_VIRTUAL_CONTROLS_MODE, virtualControlsMode).apply();
        }
    }

    private String resolveVirtualControlsMode() {
        boolean gamepadEnabled = prefConfig.onscreenController;
        boolean keysEnabled = virtualKeyOverlay != null && virtualKeyOverlay.isEnabled();
        if (gamepadEnabled != keysEnabled) {
            return gamepadEnabled ? VIRTUAL_CONTROLS_MODE_GAMEPAD : VIRTUAL_CONTROLS_MODE_KEYS;
        }
        String legacy = layoutPrefs != null ? layoutPrefs.getString(PREF_VIRTUAL_CONTROLS_MODE, null) : null;
        String saved = com.limelight.preferences.HostStreamPreferences.getString(
                this, currentHostUuid(), PREF_VIRTUAL_CONTROLS_MODE, legacy);
        if (VIRTUAL_CONTROLS_MODE_GAMEPAD.equals(saved) || VIRTUAL_CONTROLS_MODE_KEYS.equals(saved)) {
            return saved;
        }
        return VIRTUAL_CONTROLS_MODE_GAMEPAD;
    }

    private void normalizeVirtualControlsState() {
        if (!prefConfig.onscreenController || virtualKeyOverlay == null
                || !virtualKeyOverlay.isEnabled()) {
            return;
        }
        // Only one overlay may be active in the current session. Compute effective display
        // state without overwriting the other scope's persisted preference.
        if (VIRTUAL_CONTROLS_MODE_KEYS.equals(virtualControlsMode)) {
            prefConfig.onscreenController = false;
            if (virtualController != null) {
                virtualController.exitConfigurationMode();
                virtualController.hide();
            }
        } else {
            virtualKeyOverlay.setEnabled(false, false);
        }
    }

    private void setVirtualControlsEnabled(boolean enabled) {
        boolean gamepadEnabled = prefConfig.onscreenController;
        boolean keysEnabled = virtualKeyOverlay != null && virtualKeyOverlay.isEnabled();
        if (enabled) {
            if (!gamepadEnabled && !keysEnabled) {
                if (VIRTUAL_CONTROLS_MODE_KEYS.equals(virtualControlsMode)) {
                    setVirtualKeysEnabled(true, false);
                    showStreamToast(getString(R.string.stream_toast_vkeys_on));
                } else {
                    setVirtualGamepadEnabled(true, false);
                    showStreamToast(getString(R.string.stream_toast_gamepad_on));
                }
            } else {
                boolean keysMode = keysEnabled && !gamepadEnabled;
                showStreamToast(getString(keysMode
                        ? R.string.stream_toast_vkeys_on : R.string.stream_toast_gamepad_on));
            }
        } else {
            if (gamepadEnabled) {
                setVirtualGamepadEnabled(false, false);
            }
            if (keysEnabled) {
                setVirtualKeysEnabled(false, false);
            }
            if (gamepadEnabled || keysEnabled) {
                showStreamToast(getString(R.string.stream_toast_virtual_controls_off));
            }
        }
        updateStreamMenuSettingStates();
    }

    private void setVirtualControlsMode(boolean gamepad) {
        String mode = gamepad ? VIRTUAL_CONTROLS_MODE_GAMEPAD : VIRTUAL_CONTROLS_MODE_KEYS;
        if (mode.equals(virtualControlsMode)) {
            return;
        }
        virtualControlsMode = mode;
        persistVirtualControlsMode();
        if (isVirtualControlsEnabled()) {
            if (gamepad) {
                setVirtualGamepadEnabled(true);
            } else {
                setVirtualKeysEnabled(true);
            }
        } else {
            updateStreamMenuSettingStates();
        }
    }

    void setVirtualKeysEnabled(boolean enabled) {
        setVirtualKeysEnabled(enabled, true);
    }

    private void setVirtualKeysEnabled(boolean enabled, boolean showToast) {
        if (virtualKeyOverlay == null) {
            return;
        }
        boolean wasEnabled = virtualKeyOverlay.isEnabled();
        if (enabled) {
            virtualControlsMode = VIRTUAL_CONTROLS_MODE_KEYS;
            persistVirtualControlsMode();
            if (prefConfig.onscreenController) {
                setVirtualGamepadEnabled(false, false);
            }
            if (!wasEnabled) {
                virtualKeyOverlay.setEnabled(true);
            }
            if (showToast) {
                showStreamToast(getString(R.string.stream_toast_vkeys_on));
            }
        } else {
            if (wasEnabled) {
                virtualKeyOverlay.setEnabled(false);
            }
            if (showToast && wasEnabled) {
                showStreamToast(getString(R.string.stream_toast_vkeys_off));
            }
        }
        updateStreamMenuSettingStates();
        refreshRightDock();
    }

    void setVirtualKeysEditMode(boolean editMode) {
        if (virtualKeyOverlay == null) {
            return;
        }
        if (editMode) {
            virtualControlsMode = VIRTUAL_CONTROLS_MODE_KEYS;
            persistVirtualControlsMode();
            if (prefConfig.onscreenController) {
                setVirtualGamepadEnabled(false, false);
            }
            if (!virtualKeyOverlay.isEnabled()) {
                setVirtualKeysEnabled(true, false);
            }
            virtualKeyOverlay.setEditMode(true);
        } else {
            virtualKeyOverlay.setEditMode(false);
        }
        updateStreamMenuSettingStates();
        refreshRightDock();
    }

    private void refreshVirtualControlsUi() {
        boolean enabled = isVirtualControlsEnabled();
        boolean keysMode = VIRTUAL_CONTROLS_MODE_KEYS.equals(virtualControlsMode);
        boolean gamepadMode = !keysMode;
        if (virtualControlsSwitch != null && virtualControlsSwitch.isChecked() != enabled) {
            updatingVirtualControlSwitches = true;
            try {
                virtualControlsSwitch.setChecked(enabled);
            } finally {
                updatingVirtualControlSwitches = false;
            }
        }
        if (virtualControlsModeRow != null) {
            virtualControlsModeRow.setVisibility(enabled ? View.VISIBLE : View.GONE);
        }
        applySegmentPillState(virtualControlsGamepadPill, gamepadMode);
        applySegmentPillState(virtualControlsKeysPill, keysMode);
        setVirtualControlRowVisibility(virtualGamepadMenuButton, enabled && gamepadMode);
        setVirtualControlRowVisibility(virtualGamepadEditMenuButton, enabled && gamepadMode);
        setVirtualControlRowVisibility(virtualGamepadResetMenuButton, enabled && gamepadMode);
        setVirtualControlRowVisibility(virtualKeysMenuButton, enabled && keysMode);
        setVirtualControlRowVisibility(virtualKeysEditMenuButton, enabled && keysMode);
        if (virtualControlsCard != null) {
            syncBentoCardDividers(virtualControlsCard);
        }
    }

    private void setVirtualControlRowVisibility(View row, boolean visible) {
        if (row == null) {
            return;
        }
        int targetVisibility = visible ? View.VISIBLE : View.GONE;
        if (row.getVisibility() != targetVisibility) {
            row.setVisibility(targetVisibility);
        }
    }

    private TextView createFloatingStatusExitPill(String text, View.OnClickListener onClick) {
        android.view.View decor = getWindow() != null ? getWindow().getDecorView() : null;
        if (decor == null || !(decor.findViewById(android.R.id.content) instanceof FrameLayout)) {
            return null;
        }
        FrameLayout content = (FrameLayout) decor.findViewById(android.R.id.content);
        TextView pill = new TextView(this);
        pill.setText(text);
        pill.setTextSize(12f);
        pill.setTextColor(0xFFFFFFFF);
        pill.setGravity(android.view.Gravity.CENTER);
        pill.setPadding(dpToPixels(14), dpToPixels(6), dpToPixels(14), dpToPixels(6));
        android.graphics.drawable.GradientDrawable bg = new android.graphics.drawable.GradientDrawable();
        bg.setColor(0xCC0F172A);
        bg.setCornerRadius(dpToPixels(999));
        bg.setStroke(Math.max(1, dpToPixels(1)), 0x668EC5D0);
        pill.setBackground(bg);
        pill.setElevation(dpToPixels(12));
        pill.setOnClickListener(onClick);
        FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.WRAP_CONTENT, FrameLayout.LayoutParams.WRAP_CONTENT,
                android.view.Gravity.TOP | android.view.Gravity.CENTER_HORIZONTAL);
        lp.topMargin = dpToPixels(12);
        content.addView(pill, lp);
        return pill;
    }

    private void updateFloatingModePills() {
        if (gameLookMode) {
            if (gameLookExitPill == null) {
                gameLookExitPill = createFloatingStatusExitPill(
                        getString(R.string.stream_tool_game_look) + " · " + getString(R.string.screen_close_panel),
                        v -> setGameLookMode(false));
            }
            if (gameLookExitPill != null) {
                gameLookExitPill.setVisibility(View.VISIBLE);
            }
        } else if (gameLookExitPill != null) {
            gameLookExitPill.setVisibility(View.GONE);
        }

        if (zoomLocked) {
            if (zoomUnlockPill == null) {
                zoomUnlockPill = createFloatingStatusExitPill(
                        getString(R.string.stream_toast_zoom_lock_on) + " · " + getString(R.string.screen_close_panel),
                        v -> setZoomLocked(false));
                if (zoomUnlockPill != null && zoomUnlockPill.getLayoutParams() instanceof FrameLayout.LayoutParams) {
                    ((FrameLayout.LayoutParams) zoomUnlockPill.getLayoutParams()).topMargin = dpToPixels(52);
                }
            }
            if (zoomUnlockPill != null) {
                zoomUnlockPill.setVisibility(View.VISIBLE);
            }
        } else if (zoomUnlockPill != null) {
            zoomUnlockPill.setVisibility(View.GONE);
        }
    }

    void setGameLookMode(boolean enabled) {
        if (this.gameLookMode == enabled) return;
        this.gameLookMode = enabled;
        cancelActiveTouches();
        if (touchCursor != null) {
            if (enabled) {
                touchCursor.setVisibility(View.GONE);
            } else {
                drawTouchPointer();
            }
        }
        showStreamToast(getString(enabled ? R.string.stream_toast_game_look_on : R.string.stream_toast_game_look_off));
        updateFloatingModePills();
        refreshRightDock();
        updateStreamMenuSettingStates();
    }

    void setZoomLocked(boolean enabled) {
        if (this.zoomLocked == enabled) return;
        this.zoomLocked = enabled;
        viewport.setZoomLocked(enabled);
        showStreamToast(getString(enabled ? R.string.stream_toast_zoom_lock_on : R.string.stream_toast_zoom_lock_off));
        updateFloatingModePills();
        refreshRightDock();
        updateStreamMenuSettingStates();
    }

    private boolean handleGameLookTouch(MotionEvent event) {
        int action = event.getActionMasked();
        switch (action) {
            case MotionEvent.ACTION_DOWN:
            case MotionEvent.ACTION_POINTER_DOWN: {
                if (gameLookPointerId == MotionEvent.INVALID_POINTER_ID) {
                    int idx = event.getActionIndex();
                    gameLookPointerId = event.getPointerId(idx);
                    gameLookLastX = event.getX(idx);
                    gameLookLastY = event.getY(idx);
                    gameLookAccumX = 0f;
                    gameLookAccumY = 0f;
                }
                return true;
            }
            case MotionEvent.ACTION_MOVE: {
                if (gameLookPointerId == MotionEvent.INVALID_POINTER_ID) return true;
                int idx = event.findPointerIndex(gameLookPointerId);
                if (idx < 0) {
                    resetGameLookTouch();
                    return true;
                }
                float totalDx = 0f;
                float totalDy = 0f;
                for (int i = 0; i < event.getHistorySize(); i++) {
                    float hx = event.getHistoricalX(idx, i);
                    float hy = event.getHistoricalY(idx, i);
                    totalDx += hx - gameLookLastX;
                    totalDy += hy - gameLookLastY;
                    gameLookLastX = hx;
                    gameLookLastY = hy;
                }
                float curX = event.getX(idx);
                float curY = event.getY(idx);
                totalDx += curX - gameLookLastX;
                totalDy += curY - gameLookLastY;
                gameLookLastX = curX;
                gameLookLastY = curY;

                float userSpeed = prefConfig != null
                        ? Math.max(0.2f, Math.min(4.0f, prefConfig.touchpadSpeedPercent / 100f))
                        : 1f;
                float sensitivity = GAME_LOOK_SENSITIVITY * userSpeed;
                gameLookAccumX += totalDx * sensitivity;
                gameLookAccumY += totalDy * sensitivity;
                int sendX = Math.round(gameLookAccumX);
                int sendY = Math.round(gameLookAccumY);
                if ((sendX != 0 || sendY != 0) && conn != null) {
                    gameLookAccumX -= sendX;
                    gameLookAccumY -= sendY;
                    sendX = Math.max(Short.MIN_VALUE, Math.min(Short.MAX_VALUE, sendX));
                    sendY = Math.max(Short.MIN_VALUE, Math.min(Short.MAX_VALUE, sendY));
                    conn.sendMouseMove((short) sendX, (short) sendY);
                }
                return true;
            }
            case MotionEvent.ACTION_POINTER_UP: {
                int idx = event.getActionIndex();
                if (event.getPointerId(idx) == gameLookPointerId) {
                    resetGameLookTouch();
                }
                return true;
            }
            case MotionEvent.ACTION_UP:
            case MotionEvent.ACTION_CANCEL:
                resetGameLookTouch();
                return true;
            default:
                return true;
        }
    }

    void refreshRightDock() {
        LinearLayout dock = findViewById(R.id.streamQuickDock);
        View dockContainer = rightDockContainer();
        if (dock != null && dockContainer != null) {
            populateRightDock(dock);
            for (int i = 0; i < dock.getChildCount(); i++) {
                installRightDockChildDrag(dock.getChildAt(i), dockContainer);
            }
            scheduleEdgeHandleIdleDim();
            boolean showRightDock = StreamLayout.rightDockEnabled(layoutPrefs);
            if (usesBottomShortcuts()) {
                dockContainer.setVisibility(showRightDock ? View.VISIBLE : View.GONE);
            } else {
                boolean railAvailable = prefConfig.shortcutRailEnabled
                        && !ShortcutRailConfiguration.orderedSelection(prefConfig.shortcutRailActions).isEmpty();
                dockContainer.setVisibility(showRightDock && railAvailable && !shortcutRailOpen ? View.VISIBLE : View.GONE);
            }
        }
    }

    private boolean directTwoFingerScrolling;
    private boolean threeFingerPanning;
    private float threeFingerMidX;
    private float threeFingerMidY;

    private void updateStreamGestureExclusionRects() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || streamView == null) return;
        int w = streamView.getWidth();
        int h = streamView.getHeight();
        if (w <= 0 || h <= 0) return;
        int exclW = Math.min(w, dpToPixels(200));
        int exclH = Math.min(h, dpToPixels(200));
        // Protect the bottom-right taskbar/tray corner from Android system edge-back gestures.
        android.graphics.Rect bottomRight = new android.graphics.Rect(w - exclW, h - exclH, w, h);
        streamView.setSystemGestureExclusionRects(java.util.Collections.singletonList(bottomRight));
    }

    private boolean handlePinch(View view, MotionEvent e) {
        if (!prefConfig.touchscreenTrackpad && prefConfig.nativeMultiTouch) {
            return false;
        }
        int action = e.getActionMasked();
        if (action == MotionEvent.ACTION_DOWN) {
            pendingPinch = pinching = directTwoFingerScrolling = threeFingerPanning = false;
        }
        if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) {
            boolean wasViewportGesture = pinching || threeFingerPanning;
            boolean consumed = pinching || directTwoFingerScrolling || threeFingerPanning
                    || (!prefConfig.touchscreenTrackpad && pendingPinch);
            pendingPinch = pinching = directTwoFingerScrolling = threeFingerPanning = false;
            if (wasViewportGesture) {
                lastLocalViewportMotion = android.os.SystemClock.uptimeMillis();
            }
            return consumed;
        }
        // Trackpad mode: 3-finger drag pans the zoomed canvas (leaving 2-finger drag free for scrolling).
        if (prefConfig.touchscreenTrackpad && viewport.isZoomed() && e.getPointerCount() == 3) {
            float ratio = view == streamView ? streamView.getScaleX() : 1f;
            float offsetX = view == streamView ? streamView.getTranslationX() : view.getX() - streamView.getLeft();
            float offsetY = view == streamView ? streamView.getTranslationY() : view.getY() - streamView.getTop();
            float mx3 = (e.getX(0) + e.getX(1) + e.getX(2)) / 3f * ratio + offsetX;
            float my3 = (e.getY(0) + e.getY(1) + e.getY(2)) / 3f * ratio + offsetY;
            if (action == MotionEvent.ACTION_POINTER_DOWN) {
                cancelActiveTouches();
                pendingPinch = pinching = false;
                threeFingerPanning = true;
                threeFingerMidX = mx3;
                threeFingerMidY = my3;
                lastLocalViewportMotion = android.os.SystemClock.uptimeMillis();
                return true;
            } else if (action == MotionEvent.ACTION_MOVE && threeFingerPanning) {
                viewport.pan(mx3 - threeFingerMidX, my3 - threeFingerMidY);
                applyViewport();
                lastLocalViewportMotion = android.os.SystemClock.uptimeMillis();
                threeFingerMidX = mx3;
                threeFingerMidY = my3;
                return true;
            } else if (action == MotionEvent.ACTION_POINTER_UP && threeFingerPanning) {
                threeFingerPanning = false;
                lastLocalViewportMotion = android.os.SystemClock.uptimeMillis();
                return true;
            }
        }
        if (threeFingerPanning) {
            if (action == MotionEvent.ACTION_POINTER_UP) {
                threeFingerPanning = false;
                lastLocalViewportMotion = android.os.SystemClock.uptimeMillis();
            }
            return true;
        }
        if (action == MotionEvent.ACTION_POINTER_UP && !pinching && prefConfig.touchscreenTrackpad) {
            pendingPinch = false;
            return false;
        }
        if (action == MotionEvent.ACTION_POINTER_UP && directTwoFingerScrolling) {
            directTwoFingerScrolling = false;
            pendingPinch = false;
            return true;
        }
        if (action == MotionEvent.ACTION_POINTER_UP && pinching && e.getPointerCount() == 3) {
            int upIdx = e.getActionIndex();
            int i0 = upIdx == 0 ? 1 : 0;
            int i1 = upIdx <= 1 ? 2 : 1;
            if (e.getToolType(i0) == MotionEvent.TOOL_TYPE_FINGER &&
                    e.getToolType(i1) == MotionEvent.TOOL_TYPE_FINGER) {
                float r = view == streamView ? streamView.getScaleX() : 1f;
                float ox = view == streamView ? streamView.getTranslationX() : view.getX() - streamView.getLeft();
                float oy = view == streamView ? streamView.getTranslationY() : view.getY() - streamView.getTop();
                pinchSpan = (float)Math.hypot(e.getX(i1) - e.getX(i0), e.getY(i1) - e.getY(i0)) * r;
                pinchMidX = (e.getX(i0) + e.getX(i1)) * 0.5f * r + ox;
                pinchMidY = (e.getY(i0) + e.getY(i1)) * 0.5f * r + oy;
            }
            return true;
        }
        if (e.getPointerCount() > 2) {
            pendingPinch = false;
            if (!pinching) return false;
        }
        if (e.getPointerCount() != 2 || e.getToolType(0) != MotionEvent.TOOL_TYPE_FINGER ||
                e.getToolType(1) != MotionEvent.TOOL_TYPE_FINGER) {
            return pinching || directTwoFingerScrolling || (!prefConfig.touchscreenTrackpad && pendingPinch);
        }

        float ratio = view == streamView ? streamView.getScaleX() : 1f;
        float offsetX = view == streamView ? streamView.getTranslationX() : view.getX() - streamView.getLeft();
        float offsetY = view == streamView ? streamView.getTranslationY() : view.getY() - streamView.getTop();
        float span = (float)Math.hypot(e.getX(1) - e.getX(0), e.getY(1) - e.getY(0)) * ratio;
        float mx = (e.getX(0) + e.getX(1)) * 0.5f * ratio + offsetX;
        float my = (e.getY(0) + e.getY(1)) * 0.5f * ratio + offsetY;
        if (action == MotionEvent.ACTION_POINTER_DOWN) {
            pinchSpan = span;
            pinchMidX = mx;
            pinchMidY = my;
            if (pinching || directTwoFingerScrolling) return true;
            pendingPinch = true;
            if (!prefConfig.touchscreenTrackpad) {
                cancelActiveTouches();
                return true;
            }
            return false;
        } else if (action == MotionEvent.ACTION_MOVE && (pendingPinch || pinching || directTwoFingerScrolling)) {
            if (pendingPinch) {
                float change = Math.abs(span - pinchSpan);
                double travel = Math.hypot(mx - pinchMidX, my - pinchMidY);
                int slop = android.view.ViewConfiguration.get(this).getScaledTouchSlop();
                int kind = MoonBridge.rustPinchClassify(change, travel, slop);
                if (kind == 0) return !prefConfig.touchscreenTrackpad;
                if (kind == 1) {
                    if (prefConfig.touchscreenTrackpad) {
                        pendingPinch = false;
                        return false;
                    }
                    if (!viewport.isZoomed()) {
                        // Direct-touch mode when not zoomed: 2-finger drag emits vertical & horizontal scroll wheel.
                        pendingPinch = false;
                        directTwoFingerScrolling = true;
                        pinchMidX = mx;
                        pinchMidY = my;
                        return true;
                    }
                }
                if (prefConfig.touchscreenTrackpad) cancelActiveTouches();
                pendingPinch = false;
                pinching = true;
                // Re-anchor at the gesture-recognition point so the initial touch-slop
                // delta does not jump the focal point on the first active pinch frame.
                pinchSpan = span;
                pinchMidX = mx;
                pinchMidY = my;
                lastLocalViewportMotion = android.os.SystemClock.uptimeMillis();
                return true;
            }
            if (directTwoFingerScrolling) {
                if (conn != null) {
                    float dy = my - pinchMidY;
                    float dx = mx - pinchMidX;
                    int scrollV = Math.round(dy * 2.6f);
                    int scrollH = Math.round(-dx * 2.6f);
                    if (scrollV != 0) conn.sendMouseHighResScroll((short) Math.max(Short.MIN_VALUE, Math.min(Short.MAX_VALUE, scrollV)));
                    if (scrollH != 0) conn.sendMouseHighResHScroll((short) Math.max(Short.MIN_VALUE, Math.min(Short.MAX_VALUE, scrollH)));
                }
                pinchSpan = span;
                pinchMidX = mx;
                pinchMidY = my;
                return true;
            }
            // Keep the focal point locked under both fingers during pinch-zoom in both
            // direct-touch and trackpad modes so natural midpoint drift does not shift the view.
            boolean allowPanWithPinch = !zoomLocked;
            if (pinchSpan > 0 && span > 0) {
                if (allowPanWithPinch) {
                    viewport.pinchAndPan(span / pinchSpan, pinchMidX, pinchMidY, mx - pinchMidX, my - pinchMidY);
                } else {
                    viewport.pinch(span / pinchSpan, pinchMidX, pinchMidY);
                }
            } else if (allowPanWithPinch && viewport.isZoomed()) {
                viewport.pan(mx - pinchMidX, my - pinchMidY);
            }
            applyViewport();
            lastLocalViewportMotion = android.os.SystemClock.uptimeMillis();
            pinchSpan = span;
            pinchMidX = mx;
            pinchMidY = my;
            return true;
        }
        return pinching || directTwoFingerScrolling || (!prefConfig.touchscreenTrackpad && pendingPinch);
    }

    int dpToPixels(float dp) {
        return Math.round(dp * getResources().getDisplayMetrics().density);
    }

    private void populateRightDock(LinearLayout dock) {
        shortcutRailController.populateRightDock(dock);
    }

    private void executeRightDockItem(com.limelight.piulink.StreamRightDockConfig.Item item) {
        shortcutRailController.executeRightDockItem(item);
    }

    private void sendRightDockChord(int keyCode, byte modifiers) {
        shortcutRailController.sendRightDockChord(keyCode, modifiers);
    }

    private void setupShortcutRail() {
        shortcutRailController.setupShortcutRail();
    }

    // Keep the Game activity preference file so existing per-host choices survive upgrades.
    static boolean autoMicEnabled(Context context, String hostId) {
        return hostId != null && context.getSharedPreferences(Game.class.getName(), MODE_PRIVATE)
                .getBoolean("auto_microphone:" + hostId, false);
    }

    static void setAutoMicrophone(Context context, String hostId, boolean enabled) {
        if (hostId != null) context.getSharedPreferences(Game.class.getName(), MODE_PRIVATE).edit()
                .putBoolean("auto_microphone:" + hostId, enabled).apply();
    }

    void clickMicrophone() {
        if (remoteMic != null || micPermissionPending) demandMuted = true;
        else if (hostUsingMicrophone) {
            demandCapture = true;
        }
        toggleRemoteMicrophone();
    }

    private String resolveMicrophoneSessionId() {
        String prep = getIntent().getStringExtra(EXTRA_DISPLAY_PREPARATION);
        if (prep != null && !prep.trim().isEmpty()) {
            try {
                java.util.UUID.fromString(prep.trim());
                return prep.trim();
            } catch (IllegalArgumentException ignored) {
            }
        }
        if (fallbackMicSessionId == null) {
            fallbackMicSessionId = java.util.UUID.randomUUID().toString();
        }
        return fallbackMicSessionId;
    }

    private void toggleRemoteMicrophone() {
        if (remoteMic != null || micPermissionPending) {
            stopRemoteMicrophone();
            return;
        }
        if (!hostMicAvailable()) {
            showMicMessage(R.string.mic_host_unavailable);
            return;
        }
        if (!connected || !activityResumed || leavingStream || serverCert == null || isFinishing() || isDestroyed()) {
            showMicMessage(R.string.mic_session_required);
            return;
        }
        if (!microphoneStatusChecked) {
            showMicMessage(R.string.mic_checking_host);
            return;
        }
        boolean hasMicPermission = checkCallingOrSelfPermission(android.Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED;
        micMessage = null;
        micPermissionPending = true;
        if (!hasMicPermission) {
            updateMicControls();
            updatePipAutoEnter();
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                requestPermissions(new String[] { android.Manifest.permission.RECORD_AUDIO }, REQUEST_REMOTE_MIC);
            } else {
                micPermissionPending = false;
                showMicMessage(R.string.mic_permission);
            }
            return;
        }
        micPermissionGranted = true;
        startGrantedMicrophone();
    }

    @Override
    public void onRequestPermissionsResult(int code, String[] permissions, int[] grants) {
        super.onRequestPermissionsResult(code, permissions, grants);
        if (code == REQUEST_POST_NOTIFICATIONS) {
            notificationPermissionPending = false;
            updatePipAutoEnter();
            return;
        }
        if (code != REQUEST_REMOTE_MIC || !micPermissionPending) return;
        if (grants.length > 0 && grants[0] == PackageManager.PERMISSION_GRANTED) {
            micPermissionGranted = true;
            startGrantedMicrophone();
        } else {
            demandMuted = true;
            stopRemoteMicrophone();
            updatePipAutoEnter();
            showMicMessage(R.string.mic_permission);
            if (grants.length > 0 && !shouldShowRequestPermissionRationale(android.Manifest.permission.RECORD_AUDIO)) {
                com.limelight.utils.ReminderPreferences.offerAction(this, R.string.reminder_microphone,
                        R.string.reminder_microphone, R.string.mic_permission, R.string.mic_settings, () -> startActivity(new Intent(
                                android.provider.Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                                android.net.Uri.fromParts("package", getPackageName(), null))));
            }
        }
    }

    private void startGrantedMicrophone() {
        if (!micPermissionPending || !micPermissionGranted || !activityResumed ||
                isFinishing() || isDestroyed() || !hostMicAvailable()) return;
        micPermissionPending = micPermissionGranted = false;
        updatePipAutoEnter();
        if (!connected || leavingStream || isFinishing() || isDestroyed() || inPictureInPicture()) {
            updateMicControls();
            return;
        }
        String micHost = getIntent().getStringExtra(EXTRA_HOST);
        int micPort = com.limelight.piulink.access.DeviceAccessFlow.companionPort(this, getIntent().getStringExtra(EXTRA_PC_UUID), micHost);
        remoteMic = new RemoteMicrophone(this, micHost, micPort,
                resolveMicrophoneSessionId(), serverCert, prefConfig.requestedMicrophoneBackend, new RemoteMicrophone.Listener() {
            public void onReady(RemoteMicrophone source, String device, String backend) {
                runOnUiThread(() -> {
                    if (source != remoteMic) return;
                    micDevice = device;
                    micMessage = !"usbip".equals(backend) && !"wasapi".equals(backend) ? getString(R.string.mic_destination, device) :
                            getString(R.string.mic_destination_backend, device, "usbip".equals(backend) ? "USB/IP" : "WASAPI");
                    if (!streamMenuOpen) Toast.makeText(Game.this, micMessage, Toast.LENGTH_LONG).show();
                    updateMicControls();
                });
            }
            public void onStopped(RemoteMicrophone source, int message) {
                runOnUiThread(() -> {
                    if (source != remoteMic) return;
                    if (demandCapture) demandMuted = true;
                    stopRemoteMicrophone();
                    showMicMessage(message);
                });
            }
        });
        updateMicControls();
        remoteMic.start();
    }

    private void requestStreamAudioFocus() {
        if (audioManager == null || hasAudioFocus) {
            return;
        }
        int result;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            if (audioFocusRequest == null) {
                AudioAttributes attrs = new AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_GAME)
                        .setContentType(AudioAttributes.CONTENT_TYPE_MOVIE)
                        .build();
                audioFocusRequest = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
                        .setAudioAttributes(attrs)
                        .setAcceptsDelayedFocusGain(true)
                        .setOnAudioFocusChangeListener(audioFocusChangeListener)
                        .build();
            }
            result = audioManager.requestAudioFocus(audioFocusRequest);
        } else {
            result = audioManager.requestAudioFocus(
                    audioFocusChangeListener,
                    AudioManager.STREAM_MUSIC,
                    AudioManager.AUDIOFOCUS_GAIN);
        }
        hasAudioFocus = (result == AudioManager.AUDIOFOCUS_REQUEST_GRANTED);
    }

    private void abandonStreamAudioFocus() {
        if (audioManager == null || !hasAudioFocus) {
            return;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && audioFocusRequest != null) {
            audioManager.abandonAudioFocusRequest(audioFocusRequest);
        } else {
            audioManager.abandonAudioFocus(audioFocusChangeListener);
        }
        hasAudioFocus = false;
    }

    private Runnable stopAudioRouteObserver;

    @android.annotation.TargetApi(23)
    private Runnable observeAudioOutputs() {
        android.media.AudioDeviceCallback observer = new android.media.AudioDeviceCallback() {
            @Override public void onAudioDevicesAdded(android.media.AudioDeviceInfo[] added) {
                if (!noisyReceiverRegistered || !AndroidAudioRenderer.isNoisyMuted()) return;
                for (android.media.AudioDeviceInfo device : added) {
                    if (!device.isSink()) continue;
                    switch (device.getType()) {
                        case android.media.AudioDeviceInfo.TYPE_WIRED_HEADSET:
                        case android.media.AudioDeviceInfo.TYPE_WIRED_HEADPHONES:
                        case android.media.AudioDeviceInfo.TYPE_BLUETOOTH_A2DP:
                        case android.media.AudioDeviceInfo.TYPE_USB_HEADSET:
                        case android.media.AudioDeviceInfo.TYPE_BLE_HEADSET:
                        case android.media.AudioDeviceInfo.TYPE_HEARING_AID:
                            AndroidAudioRenderer.setNoisyMuted(false);
                            return;
                    }
                }
            }
        };
        audioManager.registerAudioDeviceCallback(observer, new android.os.Handler(getMainLooper()));
        return () -> audioManager.unregisterAudioDeviceCallback(observer);
    }

    private void registerBecomingNoisyReceiver() {
        if (noisyReceiverRegistered) {
            return;
        }
        IntentFilter filter = new IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            registerReceiver(becomingNoisyReceiver, filter, Context.RECEIVER_NOT_EXPORTED);
        } else {
            registerReceiver(becomingNoisyReceiver, filter);
        }
        noisyReceiverRegistered = true;
        if (Build.VERSION.SDK_INT >= 23 && audioManager != null) {
            stopAudioRouteObserver = observeAudioOutputs();
        }
    }

    private void unregisterBecomingNoisyReceiver() {
        if (!noisyReceiverRegistered) {
            return;
        }
        try {
            unregisterReceiver(becomingNoisyReceiver);
        } catch (IllegalArgumentException ignored) { }
        noisyReceiverRegistered = false;
        if (stopAudioRouteObserver != null) {
            stopAudioRouteObserver.run();
            stopAudioRouteObserver = null;
        }
    }

    private void stopRemoteMicrophone() {
        demandCapture = false;
        micPermissionPending = micPermissionGranted = false;
        RemoteMicrophone current = remoteMic;
        remoteMic = null;
        if (current != null) current.stop();
        micDevice = micMessage = null;
        updateMicControls();
    }

    private void showMicMessage(int message) {
        micMessage = getString(message);
        updateMicControls();
        if (!streamMenuOpen) Toast.makeText(this, message, Toast.LENGTH_LONG).show();
    }

    private boolean hostMicAvailable() {
        return prefConfig.requestedMicrophoneBackend == null
                ? !Boolean.FALSE.equals(hostMicrophoneSupported) : Boolean.TRUE.equals(hostMicrophoneSupported);
    }

    void updateMicControls() {
        if (micButton == null) return;
        int label = micPermissionPending ? R.string.mic_wait_permission : remoteMic == null ? R.string.mic_enable
                : micDevice == null ? R.string.mic_connecting : R.string.mic_mute;
        if (micButton instanceof android.widget.Switch) {
            ((android.widget.Switch)micButton).setChecked(remoteMic != null || micPermissionPending);
        } else micButton.setText(label);
        micButton.setContentDescription(getString(label));
        micButton.setSelected(micDevice != null);
        boolean available = hostMicAvailable();
        micButton.setEnabled(available && connected && microphoneStatusChecked);
        CharSequence detail = !available ? getString(R.string.mic_host_unavailable)
                : connected && !microphoneStatusChecked ? getString(R.string.mic_checking_host) : micMessage;
        micDetail.setText(detail);
        micDetail.setVisibility(detail == null ? View.GONE : View.VISIBLE);
        boolean touch = UiHelper.isTouchscreenClient(this);
        int badgeLabel = remoteMic == null && !micPermissionPending ? R.string.mic_requested
                : micDevice != null ? R.string.lunar_live_mic : label;
        micBadge.setText(touch ? badgeLabel : label);
        micBadge.setContentDescription(getString(touch && hostUsingMicrophone && remoteMic == null ? badgeLabel : label));
        micBadge.setActivated(micDevice != null);
        micBadge.setVisibility((micPermissionPending || remoteMic != null || (hostUsingMicrophone && !demandMuted)) && !streamMenuOpen && !shortcutRailOpen && !isHidingOverlays
                ? View.VISIBLE : View.GONE);
    }

    private void setupStreamMenu() {
        streamMenuPanel = findViewById(R.id.streamMenuPanel);
        streamMenuScroll = findViewById(R.id.streamMenuScroll);
        streamMenuHeaderRow = findViewById(R.id.streamMenuHeaderRow);
        streamMenuCompactBar = findViewById(R.id.streamMenuCompactBar);
        streamMenuFooter = findViewById(R.id.streamMenuFooter);
        streamMenuClose = findViewById(R.id.streamMenuClose);
        streamMenuCompactClose = findViewById(R.id.streamMenuCompactClose);
        streamMenuCompactSettings = findViewById(R.id.streamMenuCompactSettings);
        streamMenuCompactExit = findViewById(R.id.streamMenuCompactExit);
        streamMenuHandle = findViewById(R.id.streamMenuHandle);
        streamToastPill = findViewById(R.id.streamToastPill);
        boolean zh = GameStreamBentoUiHelper.isChineseLocale(this);
        float menuDensity = getResources().getDisplayMetrics().density;

        TextView titleView = findViewById(R.id.streamMenuTitle);
        if (titleView != null && pcName != null && !pcName.trim().isEmpty()) {
            titleView.setText(pcName.trim());
        }
        View statusDot = findViewById(R.id.streamMenuStatusDot);
        if (statusDot != null) {
            android.graphics.drawable.GradientDrawable dot = new android.graphics.drawable.GradientDrawable();
            dot.setShape(android.graphics.drawable.GradientDrawable.OVAL);
            dot.setColor(ContextCompat.getColor(this, R.color.plan_b_stream_ok));
            statusDot.setBackground(dot);
        }
        if (streamMenuClose != null) {
            android.graphics.drawable.GradientDrawable closeBg = new android.graphics.drawable.GradientDrawable();
            closeBg.setColor(ContextCompat.getColor(this, R.color.plan_b_stream_control));
            closeBg.setCornerRadius(dpToPixels(999));
            closeBg.setStroke(Math.max(1, dpToPixels(1)), ContextCompat.getColor(this, R.color.plan_b_stream_hairline));
            streamMenuClose.setDefaultFocusHighlightEnabled(false);
            streamMenuClose.setBackground(GameStreamBentoUiHelper.wrapWithFocusHighlight(
                    closeBg, menuDensity, 999f, false));
        }

        // The Plan B drawer floats on the physical right while its content follows reading order.
        Locale locale = UiHelper.currentLocale(this);
        streamMenuPanel.setLayoutDirection(android.text.TextUtils.getLayoutDirectionFromLocale(locale));
        setupStreamQuickTiles(findViewById(R.id.streamMenuQuickGrid));
        setupStreamMenuTabs(findViewById(R.id.streamMenuTabs));

        LinearLayout screen = streamMenuPage(StreamMenuTab.SCREEN);
        streamDisplayContent = findViewById(R.id.streamMenuDisplayContent);
        addCodecPickerCard(screen);
        hostScreenOffTile = new GameStreamBentoUiHelper.BentoFeatureTile(
                this,
                zh ? "隐私屏" : "Privacy Screen",
                zh ? "熄灭主机屏幕" : "Turn off host physical display",
                hostScreenOffEnabled,
                false,
                com.limelight.piulink.StreamHelpPopover.PRIVACY_SCREEN,
                v -> setHostScreenOffEnabled(!hostScreenOffEnabled));
        hostScreenOffMenuButton = null;
        GameStreamBentoUiHelper.addFeatureTilePair(this, screen, hostScreenOffTile, null, 0, 0, 6);

        LinearLayout screenOptionsCard = createStreamBentoSection(screen, R.string.stream_section_display_options);
        if (!television) {
            orientationMenuButton = addStreamBentoRow(screenOptionsCard, R.drawable.ic_computer,
                    R.string.stream_orientation_title, true, view -> showOrientationPickerDialog());
            refreshOrientationMenuLabel();

            final GameStreamBentoUiHelper.BentoToggleChip[] overlayChips = new GameStreamBentoUiHelper.BentoToggleChip[3];
            overlayChips[0] = new GameStreamBentoUiHelper.BentoToggleChip(
                    this, zh ? "◐ 自动变暗" : "◐ Auto Dim", StreamLayout.handleAutoDim(layoutPrefs), v -> {
                boolean next = !overlayChips[0].isActive();
                overlayChips[0].setActive(next);
                layoutPrefs.edit().putBoolean(StreamLayout.HANDLE_AUTO_DIM, next).apply();
                scheduleEdgeHandleIdleDim();
                showStreamToast(zh
                        ? (next ? "闲置自动变暗 · 已开启" : "闲置自动变暗 · 已关闭")
                        : (next ? "Idle auto-dim · ON" : "Idle auto-dim · OFF"));
            });
            overlayChips[1] = new GameStreamBentoUiHelper.BentoToggleChip(
                    this, zh ? "◉ 左悬浮球" : "◉ Left Handle", !StreamLayout.leftHandleHidden(layoutPrefs), v -> {
                boolean visible = !overlayChips[1].isActive();
                boolean hidden = !visible;
                if (hidden && !StreamLayout.rightDockEnabled(layoutPrefs)) {
                    showStreamToast(zh
                            ? "请先显示右侧快捷栏，避免隐藏所有菜单入口"
                            : "Enable Right Dock first so at least one menu entry stays visible");
                    return;
                }
                overlayChips[1].setActive(visible);
                layoutPrefs.edit().putBoolean(StreamLayout.LEFT_HANDLE_HIDDEN, hidden).apply();
                if (!streamMenuOpen && streamMenuHandle != null) {
                    streamMenuHandle.setVisibility(hidden ? View.GONE : View.VISIBLE);
                }
                if (hidden) showStreamToast(zh ? "左侧悬浮球已隐藏，按返回键可恢复并打开菜单" : "Left handle hidden; press Back to reopen menu");
                else showStreamToast(zh ? "左侧悬浮球 · 已显示" : "Left handle · ON");
            });
            leftFloatingBallChip = overlayChips[1];
            overlayChips[2] = new GameStreamBentoUiHelper.BentoToggleChip(
                    this, zh ? "▤ 右快捷栏" : "▤ Right Dock", StreamLayout.rightDockEnabled(layoutPrefs), v -> {
                boolean visible = !overlayChips[2].isActive();
                if (!visible && StreamLayout.leftHandleHidden(layoutPrefs)) {
                    showStreamToast(zh
                            ? "请先显示左侧悬浮球，避免隐藏所有菜单入口"
                            : "Enable Left Handle first so at least one menu entry stays visible");
                    return;
                }
                overlayChips[2].setActive(visible);
                layoutPrefs.edit().putBoolean(StreamLayout.RIGHT_DOCK, visible).apply();
                restoreShortcutRailVisibility();
                showStreamToast(zh
                        ? (visible ? "右侧快捷栏 · 已显示" : "右侧快捷栏 · 已隐藏")
                        : (visible ? "Right dock · ON" : "Right dock · OFF"));
            });
            GameStreamBentoUiHelper.addChipRow(this, screenOptionsCard, zh ? "界面浮层" : "Overlays",
                    com.limelight.piulink.StreamHelpPopover.OVERLAY_UI, overlayChips);
            addStreamUiOffsetRow(screenOptionsCard);
        }
        if (television) {
            TextView display = addStreamBentoRow(screenOptionsCard, R.drawable.ic_computer, R.string.quick_switch_screen,
                    true, view -> revealStreamMonitors());
            if (UiHelper.isTouchscreenClient(this)) installDisplaySwipe(display);
        }

        LinearLayout input = streamMenuPage(StreamMenuTab.INPUT);
        streamInputColumnsContainer = new LinearLayout(this);
        streamInputColumnsContainer.setOrientation(LinearLayout.VERTICAL);
        streamInputLeftCol = new LinearLayout(this);
        streamInputLeftCol.setOrientation(LinearLayout.VERTICAL);
        streamInputRightCol = new LinearLayout(this);
        streamInputRightCol.setOrientation(LinearLayout.VERTICAL);
        streamInputColumnsContainer.addView(streamInputLeftCol, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        streamInputColumnsContainer.addView(streamInputRightCol, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        input.addView(streamInputColumnsContainer, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        // Left Bento Column: Pointer & Touch (with direct 1-tap Trackpad / Direct Touch segmented pill)
        streamPointerBentoCard = GameStreamBentoUiHelper.createSectionWithHelp(
                this, streamInputLeftCol, R.string.stream_section_pointer_touch,
                com.limelight.piulink.StreamHelpPopover.TOUCH_MODE);
        if (getPackageManager().hasSystemFeature(PackageManager.FEATURE_TOUCHSCREEN)) {
            addTouchModeSegmentedRow(streamPointerBentoCard);
        }
        localCursorTile = new GameStreamBentoUiHelper.BentoFeatureTile(
                this,
                zh ? "本地光标" : "Local Cursor",
                zh ? "低延迟跟手指针" : "Low-latency local pointer",
                prefConfig.localCursor, true,
                com.limelight.piulink.StreamHelpPopover.LOCAL_CURSOR,
                v -> setLocalCursorEnabled(!prefConfig.localCursor));
        localCursorMenuButton = null;
        if (getPackageManager().hasSystemFeature(PackageManager.FEATURE_TOUCHSCREEN)) {
            gameLookTile = new GameStreamBentoUiHelper.BentoFeatureTile(
                    this,
                    zh ? "游戏模式（锁鼠）" : "Game Mouse Lock",
                    zh ? "相对锁鼠转视角，适合 3D 游戏" : "Relative camera look for 3D games",
                    gameLookMode, true,
                    com.limelight.piulink.StreamHelpPopover.GAME_LOOK,
                    v -> setGameLookMode(!gameLookMode));
            gameLookMenuButton = null;
            GameStreamBentoUiHelper.addFeatureTilePair(this, streamPointerBentoCard,
                    localCursorTile, gameLookTile, 12, 2, 8);
            addStreamBentoRow(streamPointerBentoCard, R.drawable.ic_settings_touch,
                    R.string.stream_gesture_guide_title, true,
                    view -> com.limelight.piulink.StreamGesturesGuideDialog.show(this, prefConfig.touchscreenTrackpad));
            touchpadSpeedMenuButton = addStreamBentoRow(streamPointerBentoCard, R.drawable.ic_stream_cursor,
                    R.string.touchpad_pointer_speed, true, view -> showTouchpadSpeedDialog());
            refreshTouchModeLabel();
        } else {
            GameStreamBentoUiHelper.addFeatureTilePair(this, streamPointerBentoCard,
                    localCursorTile, null, 12, 8, 8);
        }
        if (!television) {
            gyroMouseTile = new GameStreamBentoUiHelper.BentoFeatureTile(
                    this,
                    getString(R.string.stream_tool_gyro_mouse),
                    getString(R.string.stream_tool_gyro_mouse_summary),
                    prefConfig.enableGyroMouse && gyroMouseController != null && gyroMouseController.hasGyroscope(),
                    true,
                    null,
                    v -> setGyroMouseEnabled(!prefConfig.enableGyroMouse));
            GameStreamBentoUiHelper.addFeatureTilePair(this, streamPointerBentoCard,
                    gyroMouseTile, null, 12, 2, 8);
        }
        if (!television) {
            virtualControlsCard = GameStreamBentoUiHelper.createSectionWithHelp(
                    this, streamInputLeftCol, R.string.stream_section_virtual_controls,
                    com.limelight.piulink.StreamHelpPopover.GAMEPAD);
            virtualControlsSwitch = addStreamBentoSwitch(virtualControlsCard,
                    R.string.stream_virtual_controls_show, isVirtualControlsEnabled());
            virtualControlsSwitch.setOnCheckedChangeListener((button, enabled) -> {
                if (updatingVirtualControlSwitches) return;
                setVirtualControlsEnabled(enabled);
            });
            addVirtualControlsSegmentedRow(virtualControlsCard);
            virtualGamepadMenuButton = addStreamBentoRow(virtualControlsCard, R.drawable.ic_settings_touch,
                    R.string.stream_section_osc_gamepad, true, view -> showVirtualGamepadLayoutDialog());
            virtualGamepadEditMenuButton = addStreamBentoRow(virtualControlsCard, R.drawable.ic_settings,
                    R.string.stream_osc_edit_layout, false, view -> {
                        setStreamMenuOpen(false, false);
                        if (!prefConfig.onscreenController) {
                            setVirtualGamepadEnabled(true);
                        }
                        if (virtualController != null) {
                            virtualController.startEditingLayout();
                        }
                    });
            virtualGamepadResetMenuButton = addStreamBentoRow(virtualControlsCard, R.drawable.ic_settings_touch,
                    R.string.stream_osc_reset_layout, false, view -> {
                        setStreamMenuOpen(false, false);
                        finishVirtualLayoutEdits();
                        VirtualControlPresetStore.clearActivePresetId(this, VirtualControlPresetStore.Kind.GAMEPAD);
                        if (virtualController != null) {
                            virtualController.resetLayout();
                        } else {
                            com.limelight.binding.input.virtual_controller.VirtualControllerConfigurationLoader.resetProfile(this);
                            showStreamToast("已重置虚拟手柄位置");
                        }
                    });
            virtualKeysMenuButton = addStreamBentoRow(virtualControlsCard, R.drawable.ic_settings_touch,
                    R.string.menu_virtual_keys, true, view -> showVirtualKeysLayoutDialog());
            virtualKeysEditMenuButton = addStreamBentoRow(virtualControlsCard, R.drawable.ic_settings,
                    R.string.menu_edit_virtual_keys, false, view -> {
                        setStreamMenuOpen(false, false);
                        setVirtualKeysEditMode(true);
                    });
        }

        // Right Bento Column Top: Keyboard, Tools & Shortcuts merged into one clean card
        LinearLayout keyboardCard = GameStreamBentoUiHelper.createSectionWithHelp(
                this, streamInputRightCol, R.string.stream_section_keyboard,
                com.limelight.piulink.StreamHelpPopover.AUTO_KEYBOARD);
        if (usesBottomShortcuts()) {
            setupBottomShortcuts(keyboardCard);
        }
        addInputQuickActionPair(keyboardCard);
        addStreamBentoRow(keyboardCard, R.drawable.ic_stream_keyboard, R.string.stream_send_host_osk,
                false, view -> {
                    sendTouchChord(KeyEvent.KEYCODE_O,
                            (byte) (KeyboardPacket.MODIFIER_META | KeyboardPacket.MODIFIER_CTRL));
                    setStreamMenuOpen(false, false);
                    showStreamToast(getString(R.string.stream_toast_sent_host_osk));
                });
        addStreamBentoRow(keyboardCard, R.drawable.ic_stream_keyboard, R.string.stream_send_ctrl_alt_del,
                false, view -> sendCtrlAltDel());
        streamInputShortcutsCard = keyboardCard;
        if (usesBottomShortcuts()) {
            addStreamBentoSwitch(keyboardCard, R.string.auto_input_title, prefConfig.autoTextKeyboard)
                    .setOnCheckedChangeListener((button, enabled) -> {
                        prefConfig.autoTextKeyboard = enabled;
                        com.limelight.preferences.HostStreamPreferences.putBoolean(
                                this, currentHostUuid(), "checkbox_auto_text_keyboard", enabled);
                    });
            boolean keepKeyboardZoom = com.limelight.preferences.HostStreamPreferences.getBoolean(
                    this, currentHostUuid(), StreamLayout.KEEP_KEYBOARD_ZOOM,
                    layoutPrefs.getBoolean(StreamLayout.KEEP_KEYBOARD_ZOOM, false));
            android.widget.Switch keepKeyboardZoomSwitch = addStreamBentoSwitch(keyboardCard,
                    R.string.stream_keep_keyboard_zoom,
                    keepKeyboardZoom);
            keepKeyboardZoomSwitch.setOnCheckedChangeListener((button, enabled) -> {
                com.limelight.preferences.HostStreamPreferences.putBoolean(
                        this, currentHostUuid(), StreamLayout.KEEP_KEYBOARD_ZOOM, enabled);
                viewport.setKeepKeyboardZoom(enabled);
                applyViewport();
            });
        }

        micBadge = findViewById(R.id.remoteMicBadge);
        micDetail = findViewById(R.id.remoteMicDetail);
        if (UiHelper.isTouchscreenClient(this)) {
            FrameLayout.LayoutParams badge = (FrameLayout.LayoutParams) micBadge.getLayoutParams();
            // Keep the microphone off the virtual gamepad's lower-left thumbstick.
            badge.gravity = prefConfig.onscreenController
                    ? android.view.Gravity.TOP | android.view.Gravity.CENTER_HORIZONTAL
                    : android.view.Gravity.BOTTOM | android.view.Gravity.START;
            badge.setMarginStart(prefConfig.onscreenController ? 0 : dpToPixels(12));
            badge.topMargin = dpToPixels(12);
            badge.bottomMargin = dpToPixels(12);
            micBadge.setLayoutParams(badge);
        }
        micBadge.setOnClickListener(view -> {
            selectStreamMenuTab(StreamMenuTab.INPUT, false);
            showStreamMenu();
        });
        // Right Bento Column Bottom: Voice Input (with status detail neatly inside the card)
        LinearLayout voiceCard = GameStreamBentoUiHelper.createSectionWithHelp(
                this, streamInputRightCol, R.string.stream_section_voice,
                com.limelight.piulink.StreamHelpPopover.MIC);
        micButton = addStreamBentoSwitch(voiceCard, R.string.stream_mic_toggle, remoteMic != null);
        micButton.setOnClickListener(v -> { clickMicrophone(); updateMicControls(); });
        input.removeView(micDetail);
        micDetail.setTextSize(12.5f);
        micDetail.setSingleLine(false);
        micDetail.setMaxLines(2);
        micDetail.setPaddingRelative(dpToPixels(14), dpToPixels(2), dpToPixels(14), dpToPixels(14));
        voiceCard.addView(micDetail);
        if (voiceCard.getLayoutParams() instanceof LinearLayout.LayoutParams) {
            ((LinearLayout.LayoutParams) voiceCard.getLayoutParams()).bottomMargin = dpToPixels(20);
        }

        LinearLayout connection = streamMenuPage(StreamMenuTab.CONNECTION);
        LinearLayout bitrateCard = GameStreamBentoUiHelper.createSectionWithHelp(
                this, connection, R.string.stream_section_bitrate,
                com.limelight.piulink.StreamHelpPopover.BITRATE);
        setupAdvancedStreamSettings(bitrateCard);

        // 2-column Bento Feature Tiles: 弱网提醒 + 丢包保画质
        final GameStreamBentoUiHelper.BentoFeatureTile[] connTiles = new GameStreamBentoUiHelper.BentoFeatureTile[2];
        connTiles[0] = new GameStreamBentoUiHelper.BentoFeatureTile(
                this,
                zh ? "弱网提醒" : "Network Alerts",
                zh ? "高丢包时横幅提示" : "Show banner on high packet loss",
                !prefConfig.disableWarnings, false,
                com.limelight.piulink.StreamHelpPopover.NET_WARN, v -> {
            boolean enabled = !connTiles[0].isActive();
            connTiles[0].setActive(enabled);
            prefConfig.disableWarnings = !enabled;
            layoutPrefs.edit().putBoolean("checkbox_disable_warnings", !enabled).apply();
            updateConnectionWarning();
            showStreamToast(getString(enabled ? R.string.stream_toast_warnings_on : R.string.stream_toast_warnings_off));
        });
        boolean holdQuality = "quality".equals(prefConfig.autoBitrateMode);
        connTiles[1] = new GameStreamBentoUiHelper.BentoFeatureTile(
                this,
                zh ? "丢包保画质" : "Hold Quality",
                zh ? "避免文字突然发糊" : "Keep sharp text on brief packet loss",
                holdQuality, false,
                com.limelight.piulink.StreamHelpPopover.HOLD_QUALITY, v -> {
            boolean enabled = !connTiles[1].isActive();
            String mode = enabled ? "quality" : "balanced";
            if (autoBitrateSession != null && !autoBitrateSession.updateTuningMode(mode)) return;
            connTiles[1].setActive(enabled);
            prefConfig.autoBitrateMode = mode;
            PreferenceConfiguration.setAutomaticBitrateMode(this, mode);
            showStreamToast(zh
                    ? (enabled ? "丢包优先保画质 · 已开启" : "已切回均衡码率策略")
                    : (enabled ? "Hold quality on loss · ON" : "Balanced auto-bitrate · ON"));
        });
        GameStreamBentoUiHelper.addFeatureTilePair(this, connection, connTiles[0], connTiles[1], 0, 0, 10);

        // 性能浮层放最后（按 V6.7 分组顺序）
        LinearLayout networkCard = createStreamBentoSection(connection, R.string.stream_section_network);
        hudSegmentedPicker = new com.limelight.piulink.StreamHudSegmentedPicker(
                this, networkCard, hudMode, this::setHudMode);
        performanceMenuButton = null;
        String peer = getIntent().getStringExtra(EXTRA_HOST);
        if (NetHelper.isActiveNetworkVpn(this) && com.limelight.computers.DirectInviteTunnel.isEndpoint(peer)) {
            addStreamBentoRow(networkCard, R.drawable.ic_private_network, R.string.invite_vpn_choice_title, true,
                    v -> com.limelight.piulink.InviteVpnChoice.chooseInStream(this, () ->
                            Toast.makeText(this, R.string.invite_vpn_next_session, Toast.LENGTH_LONG).show()));
        }

        // 会话工具：文件传输与会话操作在前，其余开关在后
        LinearLayout session = streamMenuPage(StreamMenuTab.SESSION);
        LinearLayout sessionCard = createStreamBentoSection(session, R.string.stream_section_session_pip);
        if (!television) {
            addStreamBentoRow(sessionCard, R.drawable.ic_computer, R.string.stream_file_transfer_title, true, view -> {
                setStreamMenuOpen(false, false);
                openInStreamFileTransfer();
            });
        }
        backgroundDurationMenuButton = GameStreamBentoUiHelper.addRowWithHelp(
                this, sessionCard, R.drawable.ic_stream_clock,
                R.string.background_stream_duration, true,
                com.limelight.piulink.StreamHelpPopover.BG_KEEP,
                view -> showBackgroundDurationDialog());
        addStreamBentoRow(sessionCard, R.drawable.ic_stream_minimize, R.string.menu_enter_pip, true, view -> {
            setStreamMenuOpen(false, false);
            enterBackgroundFromMenu();
        });
        pipTile = new GameStreamBentoUiHelper.BentoFeatureTile(
                this,
                zh ? "自动画中画" : "Auto PiP",
                zh ? "切后台自动缩成小窗" : "Shrink into floating window on Home",
                prefConfig.enablePip, false,
                com.limelight.piulink.StreamHelpPopover.PIP,
                v -> setPipEnabled(!prefConfig.enablePip));
        pipMenuButton = null;
        lockOnDisconnectTile = new GameStreamBentoUiHelper.BentoFeatureTile(
                this,
                zh ? "断连锁主机" : "Lock Host on Exit",
                zh ? "退出时自动 Win+L" : "Lock remote PC (Win+L) on disconnect",
                lockOnDisconnectEnabled, false,
                com.limelight.piulink.StreamHelpPopover.LOCK_DISCONNECT,
                v -> setLockOnDisconnectEnabled(!lockOnDisconnectEnabled));
        lockOnDisconnectMenuButton = null;
        GameStreamBentoUiHelper.addFeatureTilePair(this, session, pipTile, lockOnDisconnectTile, 0, 2, 10);
        View.OnClickListener exitListener = view -> {
            setStreamMenuOpen(false, false);
            if (television) confirmTvLeave(false);
            else disconnectFromStreamMenu();
        };
        streamMenuExit = addStreamFooterExitPill(findViewById(R.id.streamMenuFooter), exitListener);
        if (streamMenuCompactSettings != null) {
            streamMenuCompactSettings.setOnClickListener(view -> openInStreamSettings());
        }
        if (streamMenuCompactExit != null) {
            android.graphics.drawable.GradientDrawable exitBg = new android.graphics.drawable.GradientDrawable();
            exitBg.setColor(0x2ECF5F55);
            exitBg.setCornerRadius(dpToPixels(999));
            exitBg.setStroke(Math.max(1, dpToPixels(1)), 0x5CF87171);
            streamMenuCompactExit.setDefaultFocusHighlightEnabled(false);
            streamMenuCompactExit.setBackground(GameStreamBentoUiHelper.wrapWithFocusHighlight(
                    exitBg, menuDensity, 999f, false));
            streamMenuCompactExit.setOnClickListener(exitListener);
        }
        virtualControlsMode = resolveVirtualControlsMode();
        normalizeVirtualControlsState();
        updateStreamMenuSettingStates();
        selectStreamMenuTab(StreamMenuTab.SCREEN, false);
        streamMenuPanel.setVisibility(View.GONE);
        streamMenuHandle.setVisibility(StreamLayout.leftHandleHidden(layoutPrefs) ? View.GONE : View.VISIBLE);
        streamMenuHandle.setOnClickListener(view -> setStreamMenuOpen(!streamMenuOpen, true));
        View.OnClickListener closeListener = view -> {
            setStreamMenuOpen(false, true);
            streamView.requestFocus();
        };
        streamMenuClose.setOnClickListener(closeListener);
        if (streamMenuCompactClose != null) {
            streamMenuCompactClose.setOnClickListener(closeListener);
        }
    }

    private void setupVirtualKeysOverlay() {
        if (television && !UiHelper.isTouchscreenClient(this)) {
            return;
        }
        FrameLayout stage = findViewById(R.id.streamVideoStage);
        View zOrderAnchor = findViewById(R.id.virtualKeysAnchor);
        if (stage == null || zOrderAnchor == null) {
            return;
        }
        // Mount controls directly in streamVideoStage (below a GONE anchor) so ViewGroup touch
        // splitting lets each finger target either StreamView or a virtual key independently.
        virtualKeyOverlay = new com.limelight.piulink.virtualkeys.VirtualKeyOverlayController(
                this,
                stage,
                zOrderAnchor,
                currentHostUuid(),
                new com.limelight.piulink.virtualkeys.VirtualKeyInputDispatcher.Sink() {
                    private double virtualMouseDragRemX;
                    private double virtualMouseDragRemY;

                    @Override
                    public void sendKeyboard(short keyWithPrefix, byte direction, byte modifiers) {
                        if (connected && conn != null) {
                            boolean send = trackVirtualKey(keyWithPrefix, direction == KeyboardPacket.KEY_DOWN);
                            if (send) sendTrackedKeyboardInput(keyWithPrefix, direction,
                                    (byte) (modifiers | keyOwners.modifiers()), (byte) 0);
                        }
                    }

                    @Override
                    public void sendMouseButton(byte button, boolean down) {
                        if (connected && conn != null) {
                            if (down) {
                                onLocalMouseButton(button);
                                conn.sendMouseButtonDown(button);
                            } else {
                                if (button == com.limelight.nvstream.input.MouseButtonPacket.BUTTON_LEFT) {
                                    virtualMouseDragRemX = 0.0;
                                    virtualMouseDragRemY = 0.0;
                                }
                                conn.sendMouseButtonUp(button);
                            }
                        }
                    }

                    @Override
                    public void sendCameraMove(int dx, int dy) {
                        if (connected && conn != null) {
                            conn.sendMouseMove((short)Math.max(Short.MIN_VALUE, Math.min(Short.MAX_VALUE, dx)),
                                    (short)Math.max(Short.MIN_VALUE, Math.min(Short.MAX_VALUE, dy)));
                        }
                    }

                    @Override
                    public void sendMouseMove(int deltaX, int deltaY) {
                        if (connected && conn != null) {
                            double viewW = streamView != null && streamView.getWidth() > 0
                                    ? streamView.getWidth() : REFERENCE_HORIZ_RES;
                            double viewH = streamView != null && streamView.getHeight() > 0
                                    ? streamView.getHeight() : REFERENCE_VERT_RES;
                            double speed = prefConfig != null
                                    ? Math.max(0.2, Math.min(4.0, prefConfig.touchpadSpeedPercent / 100.0))
                                    : 1.0;
                            double exactX = deltaX * (REFERENCE_HORIZ_RES / viewW) * speed + virtualMouseDragRemX;
                            double exactY = deltaY * (REFERENCE_VERT_RES / viewH) * speed + virtualMouseDragRemY;
                            long roundedX = Math.round(exactX);
                            long roundedY = Math.round(exactY);
                            virtualMouseDragRemX = exactX - roundedX;
                            virtualMouseDragRemY = exactY - roundedY;
                            int scaledX = (int) Math.max(Short.MIN_VALUE, Math.min(Short.MAX_VALUE, roundedX));
                            int scaledY = (int) Math.max(Short.MIN_VALUE, Math.min(Short.MAX_VALUE, roundedY));
                            if (scaledX != 0 || scaledY != 0) {
                                moveTouchPointer(scaledX, scaledY);
                            }
                        }
                    }

                    @Override
                    public void sendMouseScroll(byte clicks) {
                        if (connected && conn != null) {
                            conn.sendMouseScroll(clicks);
                        }
                    }
                });
        virtualKeyOverlay.setLayoutEditFinishedListener(() ->
                persistActiveVirtualPresetData(VirtualControlPresetStore.Kind.KEYS));
    }

    private void setupStreamQuickTiles(LinearLayout grid) {
        if (grid == null) return;
        grid.removeAllViews();
        int gap = dpToPixels(7);

        // V6.7 "常用" group header (accent bar + label)
        LinearLayout quickHeader = new LinearLayout(this);
        quickHeader.setOrientation(LinearLayout.HORIZONTAL);
        quickHeader.setGravity(android.view.Gravity.CENTER_VERTICAL);
        quickHeader.setPaddingRelative(dpToPixels(2), 0, dpToPixels(2), dpToPixels(6));
        View accentBar = new View(this);
        android.graphics.drawable.GradientDrawable barBg = new android.graphics.drawable.GradientDrawable(
                android.graphics.drawable.GradientDrawable.Orientation.TOP_BOTTOM,
                new int[]{0xFF9AD8CA, 0xFF8EC5D0});
        barBg.setCornerRadius(dpToPixels(3));
        accentBar.setBackground(barBg);
        LinearLayout.LayoutParams barLp = new LinearLayout.LayoutParams(dpToPixels(3), dpToPixels(12));
        barLp.setMarginEnd(dpToPixels(6));
        quickHeader.addView(accentBar, barLp);
        TextView quickLabel = new TextView(this);
        quickLabel.setText(GameStreamBentoUiHelper.isChineseLocale(this) ? "常用" : "Quick Actions");
        quickLabel.setTextColor(ContextCompat.getColor(this, R.color.plan_b_stream_text_secondary));
        quickLabel.setTextSize(11.5f);
        quickLabel.setTypeface(android.graphics.Typeface.create("sans-serif-medium", android.graphics.Typeface.BOLD));
        quickHeader.addView(quickLabel, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        grid.addView(quickHeader, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        LinearLayout dockRow = new LinearLayout(this);
        dockRow.setOrientation(LinearLayout.HORIZONTAL);
        TextView keyboardTile = createStreamQuickTile(R.drawable.ic_stream_keyboard, R.string.stream_quick_tile_keyboard, view -> {
            setStreamMenuOpen(false, false);
            toggleKeyboard();
        });
        TextView displayTile = createStreamQuickTile(R.drawable.ic_computer, R.string.stream_quick_tile_display, view -> {
            quickSwitchCapture(0, 0);
        });
        streamQuickPerfTile = createStreamQuickTile(R.drawable.ic_stream_stats, R.string.stream_quick_tile_perf, view ->
                cyclePerformanceOverlayMode());
        streamQuickTouchTile = createStreamQuickTile(R.drawable.ic_settings_touch,
                prefConfig.touchscreenTrackpad ? R.string.stream_quick_tile_touch_trackpad : R.string.stream_quick_tile_touch_direct,
                view -> setTouchMode(!prefConfig.touchscreenTrackpad));

        TextView[] tiles = {keyboardTile, displayTile, streamQuickPerfTile, streamQuickTouchTile};
        for (int i = 0; i < tiles.length; i++) {
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(0, dpToPixels(62), 1f);
            if (i < tiles.length - 1) lp.setMarginEnd(gap);
            dockRow.addView(tiles[i], lp);
        }

        grid.addView(dockRow, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        updateStreamQuickTiles();
    }

    private TextView createStreamQuickTile(int iconRes, int labelRes, View.OnClickListener listener) {
        TextView tile = new TextView(this);
        tile.setText(labelRes);
        tile.setTextSize(11.5f);
        tile.setTypeface(android.graphics.Typeface.create("sans-serif-medium", android.graphics.Typeface.NORMAL));
        tile.setMaxLines(1);
        tile.setSingleLine(true);
        tile.setIncludeFontPadding(false);
        tile.setEllipsize(android.text.TextUtils.TruncateAt.END);
        if (Build.VERSION.SDK_INT >= 26) {
            tile.setAutoSizeTextTypeUniformWithConfiguration(8, 12, 1, android.util.TypedValue.COMPLEX_UNIT_SP);
        }
        tile.setGravity(android.view.Gravity.CENTER);
        tile.setMinHeight(dpToPixels(62));
        tile.setPaddingRelative(dpToPixels(2), dpToPixels(8), dpToPixels(2), dpToPixels(7));
        tile.setBackgroundResource(R.drawable.bg_stream_quick_tile);
        tile.setTextColor(ContextCompat.getColor(this, R.color.plan_b_stream_text_primary));
        android.graphics.drawable.Drawable icon = getDrawable(iconRes).mutate();
        int iconSize = dpToPixels(19);
        icon.setBounds(0, 0, iconSize, iconSize);
        icon.setTint(ContextCompat.getColor(this, R.color.plan_b_stream_text_secondary));
        tile.setCompoundDrawablesRelative(null, icon, null, null);
        tile.setCompoundDrawablePadding(dpToPixels(3));
        tile.setClickable(true);
        tile.setFocusable(true);
        tile.setFocusableInTouchMode(false);
        com.limelight.utils.FluidMotion.installPressSpring(tile, 0.95f);
        tile.setOnClickListener(listener);
        return tile;
    }

    private void showOrientationPickerDialog() {
        String[] labels = {
                "自动旋转（跟随重力感应）",
                "横屏模式",
                "竖屏模式",
                "跟随电脑画面比例（默认）"
        };
        int current = currentOrientationMode();
        new android.app.AlertDialog.Builder(this)
                .setTitle("屏幕方向")
                .setSingleChoiceItems(labels, Math.max(0, Math.min(3, current)), (dialog, which) -> {
                    com.limelight.preferences.HostStreamPreferences.putInt(
                            this, currentHostUuid(), StreamLayout.ORIENTATION_MODE, which);
                    setPreferredOrientationForCurrentDisplay();
                    refreshOrientationMenuLabel();
                    showStreamToast("屏幕方向：" + labels[which]);
                    dialog.dismiss();
                })
                .setNegativeButton("取消", null)
                .show();
    }

    private void refreshOrientationMenuLabel() {
        if (orientationMenuButton == null || layoutPrefs == null) return;
        String suffix;
        switch (currentOrientationMode()) {
            case StreamLayout.ORIENTATION_SYSTEM_AUTO: suffix = "自动旋转"; break;
            case StreamLayout.ORIENTATION_LANDSCAPE: suffix = "横屏"; break;
            case StreamLayout.ORIENTATION_PORTRAIT: suffix = "竖屏"; break;
            default: suffix = "跟随桌面"; break;
        }
        orientationMenuButton.setText(getString(R.string.stream_orientation_title) + " · " + suffix);
    }

    private static final int REQUEST_IN_STREAM_UPLOAD_FILE = 4109;
    private static final int REQUEST_VIRTUAL_PRESET_IMPORT = 48121;
    private static final int REQUEST_VIRTUAL_PRESET_EXPORT = 48122;
    private static final int MAX_VIRTUAL_PRESET_IMPORT_BYTES = 1024 * 1024;

    private ComputerDetails buildCurrentTransferComputer() {
        String uuid = getIntent().getStringExtra(EXTRA_PC_UUID);
        String hostAddr = getIntent().getStringExtra(EXTRA_HOST);
        int port = getIntent().getIntExtra(EXTRA_PORT, NvHTTP.DEFAULT_HTTP_PORT);
        ComputerDetails computer = null;
        if (uuid != null && !uuid.isEmpty()) {
            com.limelight.computers.ComputerDatabaseManager db = new com.limelight.computers.ComputerDatabaseManager(this);
            try {
                computer = db.getComputerByUUID(uuid);
            } finally {
                db.close();
            }
        }
        if (computer == null) {
            computer = new ComputerDetails();
            computer.uuid = uuid;
            computer.name = pcName;
        }
        if (computer.serverCert == null && serverCert != null) {
            computer.serverCert = serverCert;
        }
        if (hostAddr != null && !hostAddr.isEmpty()) {
            computer.activeAddress = new ComputerDetails.AddressTuple(hostAddr, port);
        }
        return computer;
    }

    private void openInStreamFileTransfer() {
        String hostAddr = getIntent().getStringExtra(EXTRA_HOST);
        if (hostAddr == null || hostAddr.isEmpty()) {
            showStreamToast("当前连接地址不可用");
            return;
        }
        ComputerDetails computer = buildCurrentTransferComputer();
        com.limelight.piulink.transfer.StreamFileTransferDialog.show(this, hostAddr, computer, () -> {
            Intent pick = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            pick.addCategory(Intent.CATEGORY_OPENABLE);
            pick.setType("*/*");
            pick.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
            try {
                suppressDisconnectOnTransientActivity = true;
                startActivityForResult(pick, REQUEST_IN_STREAM_UPLOAD_FILE);
            } catch (Exception e) {
                suppressDisconnectOnTransientActivity = false;
                showStreamToast("无法打开系统文件选择器");
            }
        });
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        suppressDisconnectOnTransientActivity = false;
        if (requestCode == REQUEST_VIRTUAL_PRESET_IMPORT) {
            handleVirtualPresetImportResult(resultCode, data);
            return;
        }
        if (requestCode == REQUEST_VIRTUAL_PRESET_EXPORT) {
            handleVirtualPresetExportResult(resultCode, data);
            return;
        }
        if (requestCode != REQUEST_IN_STREAM_UPLOAD_FILE || resultCode != RESULT_OK || data == null) return;
        List<android.net.Uri> uris = new ArrayList<>();
        if (data.getClipData() != null) {
            for (int i = 0; i < data.getClipData().getItemCount(); i++) {
                android.net.Uri u = data.getClipData().getItemAt(i).getUri();
                if (u != null) uris.add(u);
            }
        } else if (data.getData() != null) {
            uris.add(data.getData());
        }
        if (uris.isEmpty()) return;

        String hostAddr = getIntent().getStringExtra(EXTRA_HOST);
        ComputerDetails computer = buildCurrentTransferComputer();
        showStreamToast("开始上传 " + uris.size() + " 个文件到电脑...");
        new Thread(() -> {
            int sent = 0;
            int failed = 0;
            String lastError = null;
            try (com.limelight.piulink.transfer.FileTransferClient client =
                         new com.limelight.piulink.transfer.FileTransferClient(this, hostAddr)) {
                client.prepareForSending(computer, () -> runOnUiThread(() -> showStreamToast("请在电脑端确认文件传输授权")));
                for (android.net.Uri uri : uris) {
                    try {
                        String name = "file.bin";
                        long size = -1;
                        try (android.database.Cursor c = getContentResolver().query(uri, null, null, null, null)) {
                            if (c != null && c.moveToFirst()) {
                                int nameIdx = c.getColumnIndex(android.provider.OpenableColumns.DISPLAY_NAME);
                                int sizeIdx = c.getColumnIndex(android.provider.OpenableColumns.SIZE);
                                if (nameIdx >= 0 && !c.isNull(nameIdx)) name = c.getString(nameIdx);
                                if (sizeIdx >= 0 && !c.isNull(sizeIdx)) size = c.getLong(sizeIdx);
                            }
                        }
                        if (size < 0) {
                            try (android.content.res.AssetFileDescriptor afd = getContentResolver().openAssetFileDescriptor(uri, "r")) {
                                if (afd != null) size = afd.getLength();
                            }
                        }
                        final String fileName = com.limelight.piulink.transfer.TransferIo.safeName(name);
                        try (java.io.InputStream in = getContentResolver().openInputStream(uri)) {
                            if (in == null) throw new java.io.IOException("无法读取文件：" + fileName);
                            if (size >= 0) {
                                client.send(fileName, size, in, null);
                            } else {
                                java.io.File temp = com.limelight.piulink.transfer.TransferIo.stageUnknown(in, getCacheDir());
                                try (java.io.FileInputStream staged = new java.io.FileInputStream(temp)) {
                                    client.send(fileName, temp.length(), staged, null);
                                } finally {
                                    temp.delete();
                                }
                            }
                        }
                        sent++;
                    } catch (Exception itemEx) {
                        failed++;
                        lastError = itemEx.getMessage();
                    }
                }
                final int totalSent = sent;
                final int totalFailed = failed;
                final String err = lastError;
                runOnUiThread(() -> {
                    if (totalFailed == 0) {
                        showStreamToast("已发送 " + totalSent + " 个文件到电脑 Downloads/PiuLink");
                    } else if (totalSent > 0) {
                        showStreamToast("已发送 " + totalSent + " 个文件，" + totalFailed + " 个失败"
                                + (err != null && !err.isEmpty() ? "：" + err : ""));
                    } else {
                        showStreamToast("文件上传失败" + (err != null && !err.isEmpty() ? "：" + err : ""));
                    }
                });
            } catch (Exception e) {
                runOnUiThread(() -> showStreamToast("文件上传失败：" + e.getMessage()));
            }
        }, "in-stream-file-upload").start();
    }

    private void addCodecPickerCard(LinearLayout parent) {
        float density = getResources().getDisplayMetrics().density;
        LinearLayout card = new LinearLayout(this);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setBackgroundResource(R.drawable.bg_stream_bento_card);
        card.setPadding(dpToPixels(12), dpToPixels(10), dpToPixels(12), dpToPixels(10));

        LinearLayout headerRow = new LinearLayout(this);
        headerRow.setOrientation(LinearLayout.HORIZONTAL);
        headerRow.setGravity(android.view.Gravity.CENTER_VERTICAL);
        headerRow.setPadding(dpToPixels(2), 0, dpToPixels(2), dpToPixels(7));

        boolean zh = GameStreamBentoUiHelper.isChineseLocale(this);
        TextView label = new TextView(this);
        label.setText(zh ? "解码方式" : "Video Codec");
        label.setTextColor(ContextCompat.getColor(this, R.color.plan_b_stream_text_secondary));
        label.setTextSize(12f);
        label.setTypeface(android.graphics.Typeface.create("sans-serif-medium", android.graphics.Typeface.NORMAL));
        headerRow.addView(label, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        TextView helpBadge = com.limelight.piulink.StreamHelpPopover.createBadge(
                this, com.limelight.piulink.StreamHelpPopover.CODEC);
        helpBadge.setFocusable(false);
        LinearLayout.LayoutParams badgeLp = new LinearLayout.LayoutParams(dpToPixels(18), dpToPixels(18));
        badgeLp.setMarginStart(dpToPixels(6));
        headerRow.addView(helpBadge, badgeLp);

        View spacer = new View(this);
        headerRow.addView(spacer, new LinearLayout.LayoutParams(0, 1, 1f));

        codecTagView = new TextView(this);
        codecTagView.setTextColor(ContextCompat.getColor(this, R.color.plan_b_stream_ok));
        codecTagView.setTextSize(11f);
        codecTagView.setTypeface(android.graphics.Typeface.create("sans-serif-medium", android.graphics.Typeface.NORMAL));
        headerRow.addView(codecTagView, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        card.addView(headerRow, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        LinearLayout track = new LinearLayout(this);
        track.setOrientation(LinearLayout.HORIZONTAL);
        track.setPadding(dpToPixels(3), dpToPixels(3), dpToPixels(3), dpToPixels(3));
        track.setBackground(GameStreamBentoUiHelper.createInsetTrackDrawable(density, 11f));

        final String[] labels = {zh ? "自动" : "Auto", "AV1", "HEVC", "H.264"};
        final String[] prefValues = {"auto", "forceav1", "forceh265", "neverh265"};
        final PreferenceConfiguration.FormatOption[] options = {
                PreferenceConfiguration.FormatOption.AUTO,
                PreferenceConfiguration.FormatOption.FORCE_AV1,
                PreferenceConfiguration.FormatOption.FORCE_HEVC,
                PreferenceConfiguration.FormatOption.FORCE_H264
        };
        for (int i = 0; i < 4; i++) {
            final int idx = i;
            TextView pill = new TextView(this);
            pill.setText(labels[i]);
            pill.setTextSize(12f);
            pill.setSingleLine(true);
            pill.setGravity(android.view.Gravity.CENTER);
            pill.setClickable(true);
            pill.setFocusable(true);
            pill.setFocusableInTouchMode(false);
            pill.setDefaultFocusHighlightEnabled(false);
            com.limelight.utils.FluidMotion.installPressSpring(pill, 0.96f);
            pill.setOnClickListener(v -> {
                prefConfig.videoFormat = options[idx];
                com.limelight.preferences.HostStreamPreferences.putString(
                        this, currentHostUuid(), "video_format", prefValues[idx]);
                syncCodecPickerSelection();
                showStreamToast(zh
                        ? ("解码方式已设为 " + labels[idx] + "，下次重连生效")
                        : ("Video codec set to " + labels[idx] + " (applies on next connect)"));
            });
            codecPills[i] = pill;
            track.addView(pill, new LinearLayout.LayoutParams(0, dpToPixels(30), 1f));
        }

        card.addView(track, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        LinearLayout.LayoutParams cardLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        cardLp.bottomMargin = dpToPixels(10);
        parent.addView(card, cardLp);
        syncCodecPickerSelection();
    }

    private void syncCodecPickerSelection() {
        float density = getResources().getDisplayMetrics().density;
        int selectedIdx = 0;
        if (prefConfig.videoFormat == PreferenceConfiguration.FormatOption.FORCE_AV1) selectedIdx = 1;
        else if (prefConfig.videoFormat == PreferenceConfiguration.FormatOption.FORCE_HEVC) selectedIdx = 2;
        else if (prefConfig.videoFormat == PreferenceConfiguration.FormatOption.FORCE_H264) selectedIdx = 3;

        int muted = ContextCompat.getColor(this, R.color.plan_b_stream_text_secondary);
        for (int i = 0; i < codecPills.length; i++) {
            TextView pill = codecPills[i];
            if (pill == null) continue;
            boolean active = (i == selectedIdx);
            pill.setSelected(active);
            pill.setTextColor(active ? 0xFF0D2024 : muted);
            pill.setTypeface(android.graphics.Typeface.create("sans-serif-medium",
                    active ? android.graphics.Typeface.BOLD : android.graphics.Typeface.NORMAL));
            pill.setBackground(GameStreamBentoUiHelper.createFocusablePillDrawable(density, 8f, active));
        }
        if (codecTagView != null) {
            boolean zh = GameStreamBentoUiHelper.isChineseLocale(this);
            String[] tags = zh
                    ? new String[]{"自动优选 · 硬解", "AV1 · 硬件解码", "HEVC · 硬件解码", "H.264 · 硬件解码"}
                    : new String[]{"Auto · HW Decode", "AV1 · HW Decode", "HEVC · HW Decode", "H.264 · HW Decode"};
            codecTagView.setText(tags[selectedIdx]);
        }
    }

    private void updateQuickTileVisual(TextView tile, boolean active) {
        if (tile == null) return;
        tile.setSelected(active);
        tile.setTextColor(active ? 0xFFAEE3EC
                : ContextCompat.getColor(this, R.color.plan_b_stream_text_primary));
        android.graphics.drawable.Drawable[] drawables = tile.getCompoundDrawablesRelative();
        if (drawables.length > 1 && drawables[1] != null) {
            drawables[1].mutate().setTint(active ? 0xFFAEE3EC
                    : ContextCompat.getColor(this, R.color.plan_b_stream_text_secondary));
        }
    }

    private void updateStreamQuickTiles() {
        if (streamQuickPerfTile != null) {
            boolean zh = GameStreamBentoUiHelper.isChineseLocale(this);
            String hudLabel = zh
                    ? (hudMode == 2 ? "HUD·详" : hudMode == 1 ? "HUD·简" : "HUD·关")
                    : (hudMode == 2 ? "HUD: Full" : hudMode == 1 ? "HUD: Lite" : "HUD: Off");
            streamQuickPerfTile.setText(hudLabel);
            updateQuickTileVisual(streamQuickPerfTile, hudMode > 0);
        }
        if (streamQuickTouchTile != null) {
            boolean trackpad = prefConfig.touchscreenTrackpad;
            streamQuickTouchTile.setText(trackpad
                    ? R.string.stream_quick_tile_touch_trackpad
                    : R.string.stream_quick_tile_touch_direct);
            updateQuickTileVisual(streamQuickTouchTile, trackpad);
        }
    }

    private void setupStreamMenuTabs(LinearLayout tabs) {
        float density = getResources().getDisplayMetrics().density;
        tabs.setBackground(GameStreamBentoUiHelper.createInsetTrackDrawable(density, 12f));
        int pad = dpToPixels(3);
        tabs.setPadding(pad, pad, pad, pad);
        for (StreamMenuTab tab : StreamMenuTab.values()) {
            TextView button = new TextView(this);
            button.setText(tab.label);
            button.setTextSize(12.5f);
            button.setTypeface(android.graphics.Typeface.create("sans-serif-medium", android.graphics.Typeface.NORMAL));
            button.setSingleLine(true);
            button.setMaxLines(1);
            button.setEllipsize(android.text.TextUtils.TruncateAt.END);
            if (Build.VERSION.SDK_INT >= 26) {
                button.setAutoSizeTextTypeUniformWithConfiguration(
                        9, 13, 1, android.util.TypedValue.COMPLEX_UNIT_SP);
            }
            button.setGravity(android.view.Gravity.CENTER);
            button.setMinHeight(dpToPixels(34));
            button.setMinWidth(0);
            button.setPaddingRelative(dpToPixels(4), dpToPixels(4), dpToPixels(4), dpToPixels(4));
            button.setFocusable(true);
            button.setFocusableInTouchMode(false);
            button.setDefaultFocusHighlightEnabled(false);
            com.limelight.utils.FluidMotion.installPressSpring(button, 0.96f);
            button.setOnClickListener(view -> selectStreamMenuTab(tab, false));
            button.setAccessibilityDelegate(new View.AccessibilityDelegate() {
                @Override
                public void onInitializeAccessibilityNodeInfo(View host,
                        android.view.accessibility.AccessibilityNodeInfo info) {
                    super.onInitializeAccessibilityNodeInfo(host, info);
                    info.setClassName(android.widget.Button.class.getName());
                    info.setCollectionItemInfo(android.view.accessibility.AccessibilityNodeInfo.CollectionItemInfo
                            .obtain(0, 1, tab.ordinal(), 1, false, host.isSelected()));
                }
            });
            streamTabButtons[tab.ordinal()] = button;
            tabs.addView(button, new LinearLayout.LayoutParams(0, dpToPixels(34), 1f));
        }
        tabs.setAccessibilityDelegate(new View.AccessibilityDelegate() {
            @Override
            public void onInitializeAccessibilityNodeInfo(View host,
                    android.view.accessibility.AccessibilityNodeInfo info) {
                super.onInitializeAccessibilityNodeInfo(host, info);
                info.setCollectionInfo(android.view.accessibility.AccessibilityNodeInfo.CollectionInfo.obtain(
                        1, streamTabButtons.length, false,
                        android.view.accessibility.AccessibilityNodeInfo.CollectionInfo.SELECTION_MODE_SINGLE));
            }
        });
    }

    LinearLayout streamMenuPage(StreamMenuTab tab) {
        return streamMenuPanel.findViewById(tab.page);
    }

    void selectStreamMenuTab(StreamMenuTab selected, boolean focus) {
        boolean changed = selected != selectedStreamTab;
        selectedStreamTab = selected;
        float density = getResources().getDisplayMetrics().density;
        int mutedColor = ContextCompat.getColor(this, R.color.plan_b_stream_text_secondary);
        for (StreamMenuTab tab : StreamMenuTab.values()) {
            boolean active = tab == selected;
            TextView button = streamTabButtons[tab.ordinal()];
            button.setSelected(active);
            button.setTextColor(active ? 0xFF0D2024 : mutedColor);
            button.setTypeface(android.graphics.Typeface.create("sans-serif-medium",
                    active ? android.graphics.Typeface.BOLD : android.graphics.Typeface.NORMAL));
            button.setBackground(GameStreamBentoUiHelper.createFocusablePillDrawable(density, 9f, active));
            streamMenuPage(tab).setVisibility(active ? View.VISIBLE : View.GONE);
        }
        if (changed) streamMenuScroll.scrollTo(0, 0);
        attachStreamDisplayControls();
        if (streamMenuOpen) revealStreamMenuTab(focus);
    }

    void revealStreamMenuTab(boolean focus) {
        TextView button = streamTabButtons[selectedStreamTab.ordinal()];
        if (focus && button.isShown()) button.requestFocus();
        button.post(() -> {
            if (!streamMenuOpen || !button.isSelected() || !button.isShown()) return;
            button.requestRectangleOnScreen(new Rect(0, 0, button.getWidth(), button.getHeight()), true);
        });
    }

    private void setupAdvancedStreamSettings(LinearLayout card) {
        TextView advanced = addStreamBentoRow(card, R.drawable.ic_settings, R.string.stream_advanced_settings, true, null);
        streamBitrateButton = addStreamBentoRow(card, R.drawable.ic_stream_stats, R.string.title_seekbar_bitrate,
                true, view -> showStreamBitrateDialog());
        streamBitrateButton.setVisibility(View.GONE);
        syncBentoCardDividers(card);
        advanced.setOnClickListener(view -> {
            boolean expanded = !view.isSelected();
            view.setSelected(expanded);
            if (Build.VERSION.SDK_INT >= 30)
                view.setStateDescription(getText(expanded ? R.string.stream_advanced_expanded : R.string.stream_advanced_collapsed));
            streamBitrateButton.setVisibility(expanded ? View.VISIBLE : View.GONE);
            syncBentoCardDividers(card);
            if (expanded) refreshStreamBitrateLabel();
        });
    }

    void setTouchMode(boolean trackpad) {
        if (prefConfig.touchscreenTrackpad == trackpad) return;
        com.limelight.preferences.HostStreamPreferences.putBoolean(
                this, currentHostUuid(), "checkbox_touchscreen_trackpad", trackpad);
        applyTouchMode(trackpad);
        showStreamToast(getString(trackpad ? R.string.stream_toast_touch_trackpad : R.string.stream_toast_touch_direct));
    }

    private void applyTouchMode(boolean trackpad) {
        cancelActiveTouches();
        prefConfig.touchscreenTrackpad = trackpad;
        if (conn != null) initializeTouchContexts();

        pendingPinch = pinching = false;
        hideTouchPointer();
        touchCursorAck = trackpad && cursorVisible;
        if (inputCaptureProvider != null && cursorVisible) {
            if (trackpad) inputCaptureProvider.hideCursor();
            else inputCaptureProvider.showCursor();
        }
        updatePointerTracking();
        refreshTouchModeLabel();
        updateStreamQuickTiles();
    }

    private void addTouchModeSegmentedRow(LinearLayout card) {
        float density = getResources().getDisplayMetrics().density;
        LinearLayout container = new LinearLayout(this);
        container.setOrientation(LinearLayout.HORIZONTAL);
        container.setPadding(dpToPixels(3), dpToPixels(3), dpToPixels(3), dpToPixels(3));
        container.setBackground(GameStreamBentoUiHelper.createInsetTrackDrawable(density, 11f));

        touchModeTrackpadPill = createSegmentPill(R.string.stream_touch_trackpad, v -> setTouchMode(true));
        touchModeDirectPill = createSegmentPill(R.string.stream_touch_direct, v -> setTouchMode(false));
        container.addView(touchModeTrackpadPill, new LinearLayout.LayoutParams(0, dpToPixels(34), 1f));
        container.addView(touchModeDirectPill, new LinearLayout.LayoutParams(0, dpToPixels(34), 1f));

        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        lp.setMargins(dpToPixels(12), dpToPixels(10), dpToPixels(12), dpToPixels(8));
        card.addView(container, lp);
    }

    private void addVirtualControlsSegmentedRow(LinearLayout card) {
        float density = getResources().getDisplayMetrics().density;
        virtualControlsModeRow = new LinearLayout(this);
        virtualControlsModeRow.setOrientation(LinearLayout.HORIZONTAL);
        virtualControlsModeRow.setPadding(dpToPixels(3), dpToPixels(3), dpToPixels(3), dpToPixels(3));
        virtualControlsModeRow.setBackground(GameStreamBentoUiHelper.createInsetTrackDrawable(density, 11f));
        virtualControlsGamepadPill = createSegmentPill(R.string.stream_virtual_mode_gamepad,
                v -> setVirtualControlsMode(true));
        virtualControlsKeysPill = createSegmentPill(R.string.stream_virtual_mode_keys,
                v -> setVirtualControlsMode(false));
        virtualControlsModeRow.addView(virtualControlsGamepadPill,
                new LinearLayout.LayoutParams(0, dpToPixels(34), 1f));
        virtualControlsModeRow.addView(virtualControlsKeysPill,
                new LinearLayout.LayoutParams(0, dpToPixels(34), 1f));
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        lp.setMargins(dpToPixels(12), dpToPixels(4), dpToPixels(12), dpToPixels(6));
        card.addView(virtualControlsModeRow, lp);
    }

    private TextView createSegmentPill(int labelRes, View.OnClickListener listener) {
        TextView pill = new TextView(this);
        pill.setText(labelRes);
        pill.setTextSize(12.5f);
        pill.setSingleLine(true);
        pill.setGravity(android.view.Gravity.CENTER);
        pill.setTypeface(android.graphics.Typeface.create("sans-serif-medium", android.graphics.Typeface.NORMAL));
        pill.setClickable(true);
        pill.setFocusable(true);
        pill.setFocusableInTouchMode(false);
        pill.setDefaultFocusHighlightEnabled(false);
        com.limelight.utils.FluidMotion.installPressSpring(pill, 0.96f);
        pill.setOnClickListener(listener);
        return pill;
    }

    private void applySegmentPillState(TextView pill, boolean selected) {
        if (pill == null) {
            return;
        }
        float density = getResources().getDisplayMetrics().density;
        int muted = ContextCompat.getColor(this, R.color.plan_b_stream_text_secondary);
        pill.setSelected(selected);
        pill.setTextColor(selected ? 0xFF0D2024 : muted);
        pill.setTypeface(android.graphics.Typeface.create("sans-serif-medium",
                selected ? android.graphics.Typeface.BOLD : android.graphics.Typeface.NORMAL));
        pill.setBackground(GameStreamBentoUiHelper.createFocusablePillDrawable(density, 8f, selected));
    }

    private void addInputQuickActionPair(LinearLayout card) {
        LinearLayout grid = new LinearLayout(this);
        grid.setOrientation(LinearLayout.VERTICAL);

        LinearLayout row1 = new LinearLayout(this);
        row1.setOrientation(LinearLayout.HORIZONTAL);
        TextView kbBtn = createCompactActionChip(R.drawable.ic_stream_keyboard, R.string.shortcut_action_keyboard, v -> {
            setStreamMenuOpen(false, false);
            toggleKeyboard();
        });
        TextView clipBtn = createCompactActionChip(R.drawable.ic_stream_keyboard, R.string.stream_tool_clipboard, v -> {
            setStreamMenuOpen(false, false);
            sendClipboardTextToHost();
        });
        LinearLayout.LayoutParams leftLp1 = new LinearLayout.LayoutParams(0, dpToPixels(38), 1f);
        leftLp1.setMarginEnd(dpToPixels(7));
        row1.addView(kbBtn, leftLp1);
        row1.addView(clipBtn, new LinearLayout.LayoutParams(0, dpToPixels(38), 1f));
        grid.addView(row1, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        if (!television || UiHelper.isTouchscreenClient(this)) {
            LinearLayout row2 = new LinearLayout(this);
            row2.setOrientation(LinearLayout.HORIZONTAL);
            TextView rightDockBtn = createCompactActionChip(R.drawable.ic_settings, R.string.stream_tool_right_dock, v -> {
                setStreamMenuOpen(false, false);
                com.limelight.piulink.StreamRightDockEditor.show(this, () -> {
                    refreshRightDock();
                    applyResponsiveStreamOverlayLayout();
                });
            });
            TextView wasdLayoutButton = createCompactActionChip(R.drawable.ic_settings_touch, R.string.stream_tool_wasd_layout, v -> {
                setStreamMenuOpen(false, false);
                setVirtualKeysEditMode(true);
            });
            LinearLayout.LayoutParams leftLp2 = new LinearLayout.LayoutParams(0, dpToPixels(38), 1f);
            leftLp2.setMarginEnd(dpToPixels(7));
            row2.addView(rightDockBtn, leftLp2);
            row2.addView(wasdLayoutButton, new LinearLayout.LayoutParams(0, dpToPixels(38), 1f));
            LinearLayout.LayoutParams row2Lp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
            row2Lp.topMargin = dpToPixels(7);
            grid.addView(row2, row2Lp);
        }

        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        lp.setMargins(dpToPixels(14), dpToPixels(10), dpToPixels(14), dpToPixels(8));
        card.addView(grid, lp);
    }

    private TextView createCompactActionChip(int iconRes, int labelRes, View.OnClickListener listener) {
        TextView chip = new TextView(this);
        chip.setText(labelRes);
        chip.setTextSize(12.5f);
        chip.setSingleLine(true);
        chip.setEllipsize(android.text.TextUtils.TruncateAt.END);
        chip.setGravity(android.view.Gravity.CENTER);
        chip.setPaddingRelative(dpToPixels(8), 0, dpToPixels(8), 0);
        chip.setBackgroundResource(R.drawable.bg_stream_quick_tile);
        chip.setTextColor(ContextCompat.getColor(this, R.color.plan_b_stream_text_primary));
        chip.setTypeface(android.graphics.Typeface.create("sans-serif-medium", android.graphics.Typeface.NORMAL));
        android.graphics.drawable.Drawable icon = getDrawable(iconRes).mutate();
        int iconSize = dpToPixels(15);
        icon.setBounds(0, 0, iconSize, iconSize);
        icon.setTint(ContextCompat.getColor(this, R.color.plan_b_stream_text_secondary));
        chip.setCompoundDrawablesRelative(icon, null, null, null);
        chip.setCompoundDrawablePadding(dpToPixels(5));
        chip.setClickable(true);
        chip.setFocusable(true);
        com.limelight.utils.FluidMotion.installPressSpring(chip, 0.96f);
        chip.setOnClickListener(listener);
        return chip;
    }

    private void refreshTouchModeLabel() {
        boolean trackpad = prefConfig.touchscreenTrackpad;
        applySegmentPillState(touchModeTrackpadPill, trackpad);
        applySegmentPillState(touchModeDirectPill, !trackpad);
        if (touchModeMenuButton != null) {
            String title = getString(R.string.stream_touch_mode_value,
                    getString(trackpad ? R.string.stream_touch_trackpad : R.string.stream_touch_direct));
            touchModeMenuButton.setText(title);
            touchModeMenuButton.setContentDescription(title);
        }
        if (touchpadSpeedMenuButton != null) {
            touchpadSpeedMenuButton.setVisibility(trackpad ? View.VISIBLE : View.GONE);
        }
        if (streamPointerBentoCard != null) {
            syncBentoCardDividers(streamPointerBentoCard);
        }
    }

    private void installDisplaySwipe(View row) {
        if (Build.VERSION.SDK_INT >= 26) row.setTooltipText(getText(R.string.screen_dock_help));
        row.setOnTouchListener(new View.OnTouchListener() {
            private float startX, startY;
            private boolean moved;
            @Override public boolean onTouch(View v, MotionEvent event) {
                switch (event.getActionMasked()) {
                    case MotionEvent.ACTION_DOWN:
                        startX = event.getRawX(); startY = event.getRawY();
                        moved = false;
                        v.getParent().requestDisallowInterceptTouchEvent(true);
                        v.setPressed(true);
                        return true;
                    case MotionEvent.ACTION_MOVE:
                        if (Math.max(Math.abs(event.getRawX() - startX), Math.abs(event.getRawY() - startY)) >= dpToPixels(24)) {
                            moved = true;
                            v.setPressed(false);
                        }
                        return true;
                    case MotionEvent.ACTION_UP:
                        v.setPressed(false);
                        v.getParent().requestDisallowInterceptTouchEvent(false);
                        float dx = event.getRawX() - startX, dy = event.getRawY() - startY;
                        if (Math.max(Math.abs(dx), Math.abs(dy)) >= dpToPixels(24) && v.hasWindowFocus()) {
                            if (Math.abs(dx) >= Math.abs(dy)) quickSwitchCapture(dx < 0 ? -1 : 1, 0);
                            else quickSwitchCapture(0, dy < 0 ? -1 : 1);
                        } else if (!moved) v.performClick();
                        return true;
                    case MotionEvent.ACTION_CANCEL:
                        v.setPressed(false);
                        v.getParent().requestDisallowInterceptTouchEvent(false);
                        return true;
                    default: return true;
                }
            }
        });
    }

    private void refreshStreamBitrateLabel() {
        if (streamBitrateButton == null) return;
        NvConnection connection = conn;
        boolean available = connected && connection != null && connection.supportsPiuLinkControl();
        String title = getString(R.string.title_seekbar_bitrate);
        if (streamBitrateChangePending) title += " · " + getString(R.string.stream_bitrate_applying);
        else if (manualStreamBitrateKbps > 0)
            title += " · " + getString(R.string.stream_bitrate_value, manualStreamBitrateKbps / 1000f);
        streamBitrateButton.setText(title);
        streamBitrateButton.setContentDescription(title);
        streamBitrateButton.setEnabled(available && !streamBitrateChangePending);
    }

    private void showStreamBitrateDialog() {
        NvConnection connection = conn;
        if (!connected || connection == null || !connection.supportsPiuLinkControl() || streamBitrateChangePending) return;
        android.widget.LinearLayout body = new android.widget.LinearLayout(this);
        body.setOrientation(android.widget.LinearLayout.VERTICAL);
        body.setPadding(dpToPixels(20), dpToPixels(8), dpToPixels(20), dpToPixels(12));
        TextView value = new TextView(this);
        value.setTextColor(ContextCompat.getColor(Game.this, R.color.home_ink));
        value.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        android.widget.SeekBar rate = new android.widget.SeekBar(this);
        rate.setMax(149);
        int current = connection.getAppliedLiveBitrate();
        if (current <= 0) current = manualStreamBitrateKbps > 0 ? manualStreamBitrateKbps : prefConfig.bitrate;
        rate.setProgress(Math.round(current / 1000f) - 1);
        rate.setContentDescription(getText(R.string.title_seekbar_bitrate));
        value.setText(getString(R.string.stream_bitrate_value, (float)(rate.getProgress() + 1)));
        rate.setOnSeekBarChangeListener(new android.widget.SeekBar.OnSeekBarChangeListener() {
            public void onProgressChanged(android.widget.SeekBar bar, int progress, boolean user) {
                value.setText(getString(R.string.stream_bitrate_value, (float)(progress + 1)));
            }
            public void onStartTrackingTouch(android.widget.SeekBar bar) { }
            public void onStopTrackingTouch(android.widget.SeekBar bar) { }
        });
        body.addView(value);
        body.addView(rate);
        TouchDialog.positionOnStreamLeft(new TouchDialog(this)
                .setTitle(R.string.title_seekbar_bitrate).setView(body)
                .setPositiveButton(R.string.stream_bitrate_apply, (dialog, which) ->
                        requestStreamBitrate(connection, (rate.getProgress() + 1) * 1000, false))
                .setNeutralButton(R.string.stream_bitrate_restore, (dialog, which) ->
                        requestStreamBitrate(connection, autoBitrateSession == null ? prefConfig.bitrate
                                : autoBitrateSession.getSelectedKbps(), true))
                .setNegativeButton(android.R.string.cancel, null).show(), this);
    }

    private void requestStreamBitrate(NvConnection connection, int kbps, boolean restore) {
        int target = Math.max(500, Math.min(150_000, kbps));
        if (!connected || conn != connection || streamBitrateChangePending) return;
        if (!connection.setLiveBitrate(target)) {
            Toast.makeText(this, R.string.stream_bitrate_failed, Toast.LENGTH_SHORT).show();
            return;
        }
        streamBitrateChangePending = true;
        refreshStreamBitrateLabel();
        final long started = android.os.SystemClock.elapsedRealtime();
        autoBitrateHandler.postDelayed(new Runnable() {
            @Override public void run() {
                if (!connected || conn != connection || leavingStream || isFinishing() || isDestroyed()) {
                    streamBitrateChangePending = false;
                    refreshStreamBitrateLabel();
                    return;
                }
                int status = MoonBridge.rustStreamBitrateStatus(target, connection.getAppliedLiveBitrate(),
                        android.os.SystemClock.elapsedRealtime() - started);
                if (status == 0) {
                    autoBitrateHandler.postDelayed(this, 200);
                    return;
                }
                streamBitrateChangePending = false;
                if (status > 0) {
                    manualStreamBitrateKbps = restore ? 0 : target;
                    lastRequestedNetworkBitrate = restore && autoBitrateSession != null ? target : 0;
                    LimeLog.info("Sidebar confirmed bitrate " + target + " Kbps");
                    showStreamToast(getString(R.string.stream_toast_bitrate_applied, target / 1000f));
                } else showStreamToast(getString(R.string.stream_bitrate_failed));
                refreshStreamBitrateLabel();
            }
        }, 200);
    }

    void showStreamMenu() {
        setStreamMenuOpen(true, true);
    }

    private LinearLayout createStreamBentoSection(LinearLayout page, int headerResource) {
        return GameStreamBentoUiHelper.createSection(this, page, headerResource);
    }

    private void addStreamBentoDivider(LinearLayout card) {
        GameStreamBentoUiHelper.addDivider(this, card);
    }

    private void syncBentoCardDividers(LinearLayout card) {
        GameStreamBentoUiHelper.syncCardDividers(card);
    }

    private TextView addStreamBentoRow(LinearLayout card, int iconResource, int textResource,
                                       boolean showChevron, View.OnClickListener clickListener) {
        return GameStreamBentoUiHelper.addRow(this, card, iconResource, textResource, showChevron, clickListener);
    }

    private android.widget.Switch addStreamBentoSwitch(LinearLayout card, int label, boolean checked) {
        return GameStreamBentoUiHelper.addSwitch(this, card, label, checked);
    }

    private View addStreamFooterExitPill(LinearLayout footer, View.OnClickListener clickListener) {
        return GameStreamBentoUiHelper.addFooterExitPill(this, footer, clickListener);
    }

    private void attachStreamDisplayControls() {
        if (!streamMenuOpen || selectedStreamTab != StreamMenuTab.SCREEN || streamDisplayAttachment != null) return;
        displaySwitchGeneration++;
        streamDisplayAttachment = showCaptureControls(streamDisplayContent, 0, 0);
        if (streamDisplayAttachment != null && usesBottomShortcuts()) {
            streamDisplayAttachment.setDesktopCoverAction(() -> {
                setStreamMenuOpen(false, false);
                com.limelight.piulink.DesktopCover.save(this, getIntent().getStringExtra(EXTRA_PC_UUID), streamView);
            });
        }
    }

    private void detachStreamDisplayControls() {
        displaySwitchGeneration++;
        if (streamDisplayAttachment == null) return;
        streamDisplayAttachment.close();
        streamDisplayAttachment = null;
    }

    private void revealStreamMonitors() {
        if (!connected || leavingStream || isHidingOverlays || isFinishing() || isDestroyed()) return;
        selectStreamMenuTab(StreamMenuTab.SCREEN, false);
        setStreamMenuOpen(true, true);
        if (streamDisplayAttachment != null) streamDisplayAttachment.revealMonitors();
    }

    private void quickSwitchCapture(int dx, int dy) {
        showCaptureControls(null, dx, dy);
    }

    private MonitorSelection.StreamDisplayAttachment showCaptureControls(LinearLayout inline, int dx, int dy) {
        if (!connected || leavingStream || isHidingOverlays || isFinishing() || isDestroyed()) return null;
        if (inline == null) {
            setStreamMenuOpen(false, false);
            setShortcutRailOpen(false, false);
        }
        String host = getIntent().getStringExtra(EXTRA_PC_UUID);
        String address = getIntent().getStringExtra(EXTRA_HOST);
        MonitorSelection.StreamSwitch stop = (endApplication, afterStopped) -> {
            if (!connected || isFinishing() || isDestroyed()) return;
            setStreamMenuOpen(false, false);
            displayedFailureDialog = true;
            setInputGrabState(false);
            stopConnection(afterStopped, endApplication, false);
        };
        MonitorSelection.StreamDisplaySelected ready =
                (index, w, h, fps, id, superScreen) -> replacePreparedStream(0, w, h, fps, id, superScreen);
        final int expectedGeneration = displaySwitchGeneration;
        MonitorSelection.StreamMode mode = new MonitorSelection.StreamMode() {
            public boolean supports(int w, int h, int fps) { return decoderRenderer.supportsLiveMode(w, h, fps); }
            public void applied(int fps) {
                if (expectedGeneration != displaySwitchGeneration || !connected || leavingStream ||
                        isFinishing() || isDestroyed() || decoderRenderer == null) return;
                applyLiveFrameRate(fps);
                updateAutoBitrateForVideoMode(prefConfig.width, prefConfig.height, fps);
                scheduleInviteBitrateRestore();
                showStreamToast(getString(R.string.stream_toast_fps_applied, fps));
            }
            @Override
            public void resolutionApplied(int width, int height, int fps, boolean virtual, String revision) {
                if (expectedGeneration != displaySwitchGeneration || !connected || leavingStream ||
                        isFinishing() || isDestroyed() || width <= 0 || height <= 0) return;
                runOnUiThread(() -> applyVideoModeOnUi(width, height, fps > 0 ? fps : prefConfig.fps));
            }
            @Override
            public void superScreenSwitched(boolean superScreen, int width, int height, int fps) {
                if (expectedGeneration != displaySwitchGeneration || !connected || leavingStream ||
                        isFinishing() || isDestroyed()) return;
                getIntent().putExtra(EXTRA_SUPER_SCREEN, superScreen);
                if (width > 0 && height > 0) {
                    // A Super Screen switch does not emit a separate captureChanged call;
                    // refresh touch/cursor mapping with the confirmed new capture size.
                    applyVideoModeOnUi(width, height, fps, width, height);
                    showStreamToast(getString(R.string.stream_toast_display_applied, width, height));
                }
                if (fps > 0) {
                    if (width <= 0 || height <= 0) {
                        applyLiveFrameRate(fps);
                        updateAutoBitrateForVideoMode(prefConfig.width, prefConfig.height, fps);
                        scheduleInviteBitrateRestore();
                    }
                    showStreamToast(getString(R.string.stream_toast_fps_applied, fps));
                }
            }
        };
        String profile = MonitorSelection.displayProfile(host, getIntent().getBooleanExtra(EXTRA_SUPER_SCREEN, false));
        String session = getIntent().getStringExtra(EXTRA_DISPLAY_PREPARATION);
        if (inline != null) {
            return MonitorSelection.attachStreamDisplays(this, profile, address, session,
                    this::onLiveCaptureChanged, mode, stop, ready, inline);
        }
        MonitorSelection.quickSwitchStreamDisplay(this, profile, address, session, dx, dy,
                this::onLiveCaptureChanged, mode, stop, ready, this::revealStreamMonitors);
        return null;
    }

    private void showTvReconnect(boolean automatic, int retryMessage, int reconnectAttempt) {
        reconnectController.showTvReconnect(automatic, retryMessage, reconnectAttempt);
    }

    private void dismissTvReconnect() {
        reconnectController.dismissTvReconnect();
    }

    private void prepareReplacementStream(int attempt) {
        reconnectController.prepareReplacementStream(attempt);
    }

    private void replacePreparedStream(int attempt, int width, int height, int fps, String requestId) {
        reconnectController.replacePreparedStream(attempt, width, height, fps, requestId);
    }

    private void replacePreparedStream(int attempt, int width, int height, int fps, String requestId, boolean superScreen) {
        reconnectController.replacePreparedStream(attempt, width, height, fps, requestId, superScreen);
    }

    private void setHostScreenOffEnabled(boolean enabled) {
        if (!connected || conn == null || !conn.supportsPiuLinkControl() || !conn.setHostScreenOff(enabled)) {
            updateStreamMenuSettingStates();
            showStreamToast(getString(R.string.stream_toast_host_screen_off_unsupported));
            return;
        }
        final int gen = ++hostScreenOffPollGen;
        final boolean previous = hostScreenOffEnabled;
        pollHostScreenOffAck(gen, enabled, previous, 0);
    }

    private void pollHostScreenOffAck(int gen, boolean targetEnabled, boolean previous, int attempt) {
        if (gen != hostScreenOffPollGen || isFinishing() || isDestroyed()) return;
        int ack = (connected && conn != null) ? conn.getHostScreenOffState() : -1;
        if (ack == 2) {
            hostScreenOffEnabled = true;
            com.limelight.preferences.HostStreamPreferences.putBoolean(
                    this, currentHostUuid(), PREF_HOST_SCREEN_OFF, true);
            updateStreamMenuSettingStates();
            showStreamToast(getString(R.string.stream_toast_host_screen_off));
            return;
        }
        if (ack == 1) {
            hostScreenOffEnabled = false;
            com.limelight.preferences.HostStreamPreferences.putBoolean(
                    this, currentHostUuid(), PREF_HOST_SCREEN_OFF, false);
            updateStreamMenuSettingStates();
            showStreamToast(getString(R.string.stream_toast_host_screen_on));
            return;
        }
        if (ack == 0 || attempt >= 15) {
            hostScreenOffEnabled = ack == 0 ? false : previous;
            updateStreamMenuSettingStates();
            showStreamToast(getString(R.string.stream_toast_host_screen_off_unsupported));
            return;
        }
        if (streamMenuPanel != null) {
            streamMenuPanel.postDelayed(() -> pollHostScreenOffAck(gen, targetEnabled, previous, attempt + 1), 100);
        }
    }

    private void setLockOnDisconnectEnabled(boolean enabled) {
        if (!connected || conn == null || !conn.supportsPiuLinkControl() || !conn.setLockOnDisconnect(enabled)) {
            updateStreamMenuSettingStates();
            showStreamToast(getString(R.string.stream_toast_lock_on_disconnect_unsupported));
            return;
        }
        final int gen = ++lockOnDisconnectPollGen;
        final boolean previous = lockOnDisconnectEnabled;
        pollLockOnDisconnectAck(gen, enabled, previous, 0);
    }

    private void pollLockOnDisconnectAck(int gen, boolean targetEnabled, boolean previous, int attempt) {
        if (gen != lockOnDisconnectPollGen || isFinishing() || isDestroyed()) return;
        int ack = (connected && conn != null) ? conn.getLockOnDisconnectState() : -1;
        if (ack == 2) {
            lockOnDisconnectEnabled = true;
            com.limelight.preferences.HostStreamPreferences.putBoolean(
                    this, currentHostUuid(), PREF_LOCK_ON_DISCONNECT, true);
            updateStreamMenuSettingStates();
            showStreamToast(getString(R.string.stream_toast_lock_on_disconnect_on));
            return;
        }
        if (ack == 1) {
            lockOnDisconnectEnabled = false;
            com.limelight.preferences.HostStreamPreferences.putBoolean(
                    this, currentHostUuid(), PREF_LOCK_ON_DISCONNECT, false);
            updateStreamMenuSettingStates();
            showStreamToast(getString(R.string.stream_toast_lock_on_disconnect_off));
            return;
        }
        if (ack == 0 || attempt >= 15) {
            lockOnDisconnectEnabled = ack == 0 ? false : previous;
            updateStreamMenuSettingStates();
            showStreamToast(getString(R.string.stream_toast_lock_on_disconnect_unsupported));
            return;
        }
        if (streamMenuPanel != null) {
            streamMenuPanel.postDelayed(() -> pollLockOnDisconnectAck(gen, targetEnabled, previous, attempt + 1), 100);
        }
    }

    private void sendCtrlAltDel() {
        if (!connected || conn == null) return;
        final short vkCtrl = (short) (0x8000 | 0x11);
        final short vkAlt = (short) (0x8000 | 0x12);
        final short vkDel = (short) (0x8000 | 0x2E);
        final byte modCtrl = KeyboardPacket.MODIFIER_CTRL;
        final byte modCtrlAlt = (byte) (KeyboardPacket.MODIFIER_CTRL | KeyboardPacket.MODIFIER_ALT);
        conn.sendKeyboardInput(vkCtrl, KeyboardPacket.KEY_DOWN, modCtrl, (byte) 0);
        conn.sendKeyboardInput(vkAlt, KeyboardPacket.KEY_DOWN, modCtrlAlt, (byte) 0);
        conn.sendKeyboardInput(vkDel, KeyboardPacket.KEY_DOWN, modCtrlAlt, (byte) 0);
        conn.sendKeyboardInput(vkDel, KeyboardPacket.KEY_UP, modCtrlAlt, (byte) 0);
        conn.sendKeyboardInput(vkAlt, KeyboardPacket.KEY_UP, modCtrl, (byte) 0);
        conn.sendKeyboardInput(vkCtrl, KeyboardPacket.KEY_UP, (byte) 0, (byte) 0);
        showStreamToast(getString(R.string.stream_toast_sent_ctrl_alt_del));
    }

    private void setLocalCursorEnabled(boolean enabled) {
        prefConfig.localCursor = enabled;
        com.limelight.preferences.HostStreamPreferences.putBoolean(
                this, currentHostUuid(), "checkbox_local_cursor", enabled);
        updateLocalCursor(enabled);
        updateStreamMenuSettingStates();
        showStreamToast(getString(enabled ? R.string.stream_toast_cursor_on : R.string.stream_toast_cursor_off));
    }

    private void applyGyroMousePreferences() {
        if (gyroMouseController == null || prefConfig == null) return;
        gyroMouseController.setSensitivity(prefConfig.getGyroMouseSensitivityMultiplier());
        gyroMouseController.setInvertX(prefConfig.gyroMouseInvertX);
        gyroMouseController.setInvertY(prefConfig.gyroMouseInvertY);
        gyroMouseController.setEnabled(prefConfig.enableGyroMouse && gyroMouseController.hasGyroscope());
    }

    private void syncGyroMouseState() {
        if (gyroMouseController == null || prefConfig == null) return;
        if (connected && activityResumed && !leavingStream && !inPictureInPicture()
                && prefConfig.enableGyroMouse && gyroMouseController.hasGyroscope()) {
            gyroMouseController.setEnabled(true);
            gyroMouseController.start();
        } else {
            gyroMouseController.stop();
        }
    }

    void resetGyroMouse() {
        if (gyroMouseController != null) {
            gyroMouseController.reset();
        }
    }

    private void setGyroMouseEnabled(boolean enabled) {
        if (enabled && (gyroMouseController == null || !gyroMouseController.hasGyroscope())) {
            prefConfig.enableGyroMouse = false;
            updateStreamMenuSettingStates();
            showStreamToast(getString(R.string.stream_toast_gyro_mouse_unavailable));
            return;
        }
        prefConfig.enableGyroMouse = enabled;
        android.preference.PreferenceManager.getDefaultSharedPreferences(this).edit()
                .putBoolean(PreferenceConfiguration.GYRO_MOUSE_PREF_STRING, enabled)
                .apply();
        com.limelight.preferences.HostStreamPreferences.putBoolean(
                this, currentHostUuid(), PreferenceConfiguration.GYRO_MOUSE_PREF_STRING, enabled);
        applyGyroMousePreferences();
        syncGyroMouseState();
        updateStreamMenuSettingStates();
        showStreamToast(getString(enabled ? R.string.stream_toast_gyro_mouse_on : R.string.stream_toast_gyro_mouse_off));
    }

private String hudModeKey(int mode) {
        return GameHudController.modeKey(mode);
    }

    private String hudModeLabel(int mode) {
        return GameHudController.modeLabel(mode);
    }

    void updatePerformanceOverlayGeometry() {
        if (performanceOverlayView == null || streamView == null) return;
        int margin = dpToPixels(10);
        int videoWidth = streamView.getWidth() > 0 ? streamView.getWidth() : streamView.getMeasuredWidth();
        int available = videoWidth > 0 ? Math.max(dpToPixels(180), videoWidth - margin * 2) : dpToPixels(420);
        int width = Math.min(dpToPixels(460), available);
        FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) performanceOverlayView.getLayoutParams();
        if (lp.width != width) {
            lp.width = width;
            performanceOverlayView.setLayoutParams(lp);
        }
        float x = streamView.getLeft() + margin;
        float y = streamView.getTop() + margin;
        performanceOverlayView.setX(Math.max(0f, x));
        performanceOverlayView.setY(Math.max(0f, y));
        if (gestureHintView != null && gestureHintView.getVisibility() == View.VISIBLE) {
            positionGestureHint();
        }
    }

    void cyclePerformanceOverlayMode() {
        hudController.cycleMode();
    }

    private void setPerformanceOverlayEnabled(boolean enabled) {
        hudController.setEnabled(enabled);
    }

    private void setHudMode(int newMode) {
        hudController.setMode(newMode);
    }

    private void startHudTicker() {
        hudController.startTicker();
    }

    private void stopHudTicker() {
        hudController.stopTicker();
    }

    private void refreshRustHudNow(boolean allowLog) {
        hudController.refreshRustHudNow(allowLog);
    }

    private void setPipEnabled(boolean enabled) {
        prefConfig.enablePip = enabled;
        com.limelight.preferences.HostStreamPreferences.putBoolean(
                this, currentHostUuid(), "checkbox_enable_pip", enabled);
        if (!enabled) {
            stopBackgroundStreamService();
        } else {
            maybeRequestNotificationPermissionInForeground();
        }
        updatePipAutoEnter();
        updateStreamMenuSettingStates();
        showStreamToast(getString(enabled ? R.string.stream_toast_pip_on : R.string.stream_toast_pip_off));
    }

    void updateStreamMenuSettingStates() {
        if (hostScreenOffTile != null) {
            hostScreenOffTile.setActive(hostScreenOffEnabled);
        } else if (hostScreenOffMenuButton instanceof android.widget.Switch)
            ((android.widget.Switch)hostScreenOffMenuButton).setChecked(hostScreenOffEnabled);
        else updateBooleanMenuButton(hostScreenOffMenuButton,
                R.string.stream_host_screen_off, hostScreenOffEnabled);
        if (lockOnDisconnectTile != null) {
            lockOnDisconnectTile.setActive(lockOnDisconnectEnabled);
        } else if (lockOnDisconnectMenuButton instanceof android.widget.Switch)
            ((android.widget.Switch)lockOnDisconnectMenuButton).setChecked(lockOnDisconnectEnabled);
        else updateBooleanMenuButton(lockOnDisconnectMenuButton,
                R.string.stream_lock_on_disconnect, lockOnDisconnectEnabled);
        if (localCursorTile != null) {
            localCursorTile.setActive(prefConfig.localCursor);
        } else if (localCursorMenuButton instanceof android.widget.Switch)
            ((android.widget.Switch)localCursorMenuButton).setChecked(prefConfig.localCursor);
        else updateBooleanMenuButton(localCursorMenuButton,
                R.string.title_checkbox_local_cursor, prefConfig.localCursor);
        if (gameLookTile != null) {
            gameLookTile.setActive(gameLookMode);
        } else if (gameLookMenuButton instanceof android.widget.Switch)
            ((android.widget.Switch)gameLookMenuButton).setChecked(gameLookMode);
        else updateBooleanMenuButton(gameLookMenuButton,
                R.string.stream_tool_game_look, gameLookMode);
        if (gyroMouseTile != null) {
            gyroMouseTile.setActive(prefConfig.enableGyroMouse
                    && gyroMouseController != null && gyroMouseController.hasGyroscope());
        }
        refreshVirtualGamepadMenuLabel();
        refreshVirtualKeysMenuLabel();
        refreshVirtualControlsUi();
        if (hudSegmentedPicker != null) {
            hudSegmentedPicker.syncSelection(hudMode);
        }
        if (performanceMenuButton != null) {
            String perfLabel = getString(R.string.title_enable_perf_overlay) + " · " + hudModeLabel(hudMode);
            performanceMenuButton.setText(perfLabel);
            performanceMenuButton.setContentDescription(perfLabel);
        }
        if (pipTile != null) {
            pipTile.setActive(prefConfig.enablePip);
        } else {
            updateBooleanMenuButton(pipMenuButton,
                    R.string.menu_auto_pip, prefConfig.enablePip);
        }
        updateStreamQuickTiles();
        if (backgroundDurationMenuButton != null) {
            SharedPreferences preferences = android.preference.PreferenceManager
                    .getDefaultSharedPreferences(this);
            String minutes = preferences.getString("list_background_timeout", "15");
            String state = "0".equals(minutes)
                    ? getString(R.string.background_duration_never)
                    : getString(R.string.background_duration_minutes_compact, minutes);
            backgroundDurationMenuButton.setText(getString(R.string.background_stream_duration) + " · " + state);
            backgroundDurationMenuButton.setContentDescription(getString(R.string.background_stream_duration) + " · " + state);
        }
    }

    private void updateBooleanMenuButton(TextView button, int titleResource, boolean enabled) {
        if (button == null) return;
        button.setText(getString(titleResource) + " · " +
                getString(enabled ? R.string.setting_state_on : R.string.setting_state_off));
        button.setContentDescription(getString(titleResource) + " · " +
                getString(enabled ? R.string.setting_state_on : R.string.setting_state_off));
        button.setSelected(enabled);
    }

    private void refreshVirtualGamepadMenuLabel() {
        if (virtualGamepadMenuButton == null) return;
        boolean enabled = prefConfig.onscreenController;
        String state = enabled
                ? currentVirtualPresetDisplayName(VirtualControlPresetStore.Kind.GAMEPAD)
                : getString(R.string.setting_state_off);
        String label = getString(R.string.stream_virtual_preset_scheme) + " · " + state;
        virtualGamepadMenuButton.setText(label);
        virtualGamepadMenuButton.setContentDescription(label);
        virtualGamepadMenuButton.setSelected(enabled);
    }

    private void refreshVirtualKeysMenuLabel() {
        if (virtualKeysMenuButton == null) return;
        boolean enabled = virtualKeyOverlay != null && virtualKeyOverlay.isEnabled();
        String state = enabled
                ? currentVirtualPresetDisplayName(VirtualControlPresetStore.Kind.KEYS)
                : getString(R.string.setting_state_off);
        String label = getString(R.string.stream_virtual_preset_scheme) + " · " + state;
        virtualKeysMenuButton.setText(label);
        virtualKeysMenuButton.setContentDescription(label);
        virtualKeysMenuButton.setSelected(enabled);
    }

    void setStreamMenuOpen(boolean open, boolean animate) {
        if (isHidingOverlays || streamMenuPanel == null || streamMenuHandle == null || open == streamMenuOpen) return;
        streamMenuPanel.animate().cancel();
        streamMenuOpen = open;
        resetGyroMouse();
        if (open) { hidePcKeyboard(); refreshStreamBitrateLabel(); }
        if (open) {
            releaseForwardedKeys();
            neutralizeRemoteGamepads();
            if (virtualKeyOverlay != null) virtualKeyOverlay.releaseAllInputs();
            streamView.invalidateInputSession();
        }
        onOverlayFocusChanged();
        syncKeyboardOwner();
        int travel = -((streamMenuPanel.getWidth() > 0 ? streamMenuPanel.getWidth() : dpToPixels(360)) + dpToPixels(24));
        int restingOffset = resolveStreamMenuOffsetPx();
        android.view.animation.Interpolator drawerEase = Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP
                ? new android.view.animation.PathInterpolator(0.22f, 1f, 0.36f, 1f)
                : new DecelerateInterpolator();
        if (open) {
            if (shortcutRailOpen) setShortcutRailOpen(false, false);
            applyResponsiveStreamOverlayLayout();
            if (performanceOverlayView != null) {
                performanceOverlayView.setVisibility(View.GONE);
            }
            updateStreamMenuSettingStates();
            refreshRightDock();
            streamMenuHandle.setVisibility(View.GONE);
            streamMenuPanel.setVisibility(View.VISIBLE);
            streamMenuPanel.bringToFront();
            streamMenuPanel.setTranslationX(animate ? travel : restingOffset);
            streamMenuPanel.animate().translationX(restingOffset).setDuration(animate ? 220 : 0)
                    .setInterpolator(drawerEase).start();
            attachStreamDisplayControls();
            revealStreamMenuTab(!streamMenuPanel.isInTouchMode());
            updateStreamOverlayScrim();
            return;
        }

        detachStreamDisplayControls();
        if (performanceOverlayView != null && hudMode != HUD_MODE_OFF && !isHidingOverlays) {
            performanceOverlayView.setVisibility(View.VISIBLE);
        }
        if (streamMenuPanel.hasFocus()) streamView.requestFocus();
        if (animate && streamMenuPanel.getVisibility() == View.VISIBLE) {
            streamMenuPanel.animate().translationX(travel).setDuration(180)
                    .setInterpolator(drawerEase).withEndAction(() -> {
                        streamMenuPanel.setVisibility(View.GONE);
                        streamMenuPanel.setTranslationX(resolveStreamMenuOffsetPx());
                        if (!isHidingOverlays && !StreamLayout.leftHandleHidden(layoutPrefs)) {
                            streamMenuHandle.setVisibility(View.VISIBLE);
                            scheduleEdgeHandleIdleDim();
                        }
                    }).start();
        }
        else {
            streamMenuPanel.setVisibility(View.GONE);
            streamMenuPanel.setTranslationX(restingOffset);
            if (!isHidingOverlays && !StreamLayout.leftHandleHidden(layoutPrefs)) {
                streamMenuHandle.setVisibility(View.VISIBLE);
                scheduleEdgeHandleIdleDim();
            }
        }
        updateStreamOverlayScrim();
    }

    private void showFirstTimeStreamOnboarding() {
        if (television || layoutPrefs == null || isFinishing() || isDestroyed()) return;
        if (layoutPrefs.getBoolean("stream_onboarding_seen", false)) return;
        TextView banner = findViewById(R.id.streamOnboardingBanner);
        if (banner == null || banner.getVisibility() == View.VISIBLE) return;
        banner.setText((prefConfig != null && prefConfig.touchscreenTrackpad)
                ? "拖动移动光标 · 双指轻点 = 右键 · 双指滚动"
                : "单指点击/拖动 · 单指长按 = 右键 · 双指捏合缩放");
        Runnable dismiss = () -> {
            layoutPrefs.edit().putBoolean("stream_onboarding_seen", true).apply();
            if (banner.getVisibility() != View.VISIBLE) return;
            banner.animate().alpha(0f).setDuration(180).withEndAction(() -> banner.setVisibility(View.GONE)).start();
        };
        banner.setOnClickListener(v -> {
            banner.removeCallbacks(dismiss);
            dismiss.run();
        });
        banner.setAlpha(0f);
        banner.setVisibility(View.VISIBLE);
        banner.bringToFront();
        banner.animate().alpha(1f).setDuration(220).start();
        banner.postDelayed(dismiss, 8000L);
    }

    /** Plan B non-blocking 2.2s top toast pill for live hot-apply feedback. */
    void showStreamToast(CharSequence message) {
        if (streamToastPill == null || message == null || message.length() == 0 || isFinishing() || isDestroyed()) {
            return;
        }
        streamToastPill.removeCallbacks(hideStreamToastRunnable);
        streamToastPill.animate().cancel();
        streamToastPill.setText(message);
        streamToastPill.setVisibility(View.VISIBLE);
        streamToastPill.setAlpha(0f);
        streamToastPill.setTranslationY(-dpToPixels(18));
        streamToastPill.animate()
                .alpha(1f)
                .translationY(0f)
                .setDuration(180)
                .setInterpolator(new DecelerateInterpolator())
                .start();
        streamToastPill.postDelayed(hideStreamToastRunnable, 2200L);
    }

    private void hideStreamToast() {
        if (streamToastPill == null || streamToastPill.getVisibility() != View.VISIBLE) return;
        streamToastPill.animate().cancel();
        streamToastPill.animate()
                .alpha(0f)
                .translationY(-dpToPixels(12))
                .setDuration(180)
                .setInterpolator(new DecelerateInterpolator())
                .withEndAction(() -> {
                    if (streamToastPill != null) {
                        streamToastPill.setVisibility(View.GONE);
                        streamToastPill.setTranslationY(0f);
                    }
                })
                .start();
    }

    void enterBackgroundFromMenu() {
        if (!connected || !getPackageManager().hasSystemFeature(PackageManager.FEATURE_PICTURE_IN_PICTURE)) {
            Toast.makeText(this, R.string.background_stream_unavailable, Toast.LENGTH_SHORT).show();
            return;
        }
        try {
            if (enterPictureInPictureMode(getPictureInPictureParams(false))) {
                backgroundTransitionRequested = true;
                syncPipOverlayState(true);
                startBackgroundStreamService();
            } else {
                Toast.makeText(this, R.string.background_stream_unavailable, Toast.LENGTH_SHORT).show();
            }
        }
        catch (IllegalStateException | IllegalArgumentException exception) {
            Toast.makeText(this, R.string.background_stream_unavailable, Toast.LENGTH_SHORT).show();
        }
    }

    void disconnectFromStreamMenu() {
        if (leavingStream) return;
        leavingStream = true;
        stopBackgroundStreamService();
        displayedFailureDialog = true;
        reconnectHandler.removeCallbacksAndMessages(null);
        setInputGrabState(false);
        LimeLog.info("Leaving stream from menu; finishing Activity before connection cleanup");
        stopConnection(null, !television);
        finish();
    }

    private AlertDialog leaveConfirmDialog;

    private void confirmTvLeave() {
        confirmTvLeave(false);
    }

    private void confirmTvLeave(boolean offerStreamMenu) {
        if (leavingStream || isFinishing() || isDestroyed()) return;
        if (leaveConfirmDialog != null && leaveConfirmDialog.isShowing()) return;
        if (television) {
            AlertDialog.Builder builder = new TouchDialog(this)
                    .setTitle(R.string.tv_leave_title)
                    .setMessage(R.string.tv_leave_message)
                    .setPositiveButton(R.string.stream_disconnect, (d, w) -> disconnectFromStreamMenu())
                    .setNegativeButton(R.string.tv_continue_stream, (d, w) -> {
                        if (streamView != null) streamView.requestFocus();
                    });
            if (offerStreamMenu) {
                builder.setNeutralButton(R.string.stream_menu_open, (d, w) -> showStreamMenu());
            }
            AlertDialog dialog = builder.show();
            leaveConfirmDialog = dialog;
            if (dialog != null) {
                dialog.setOnDismissListener(d -> {
                    if (leaveConfirmDialog == dialog) leaveConfirmDialog = null;
                });
                android.widget.Button preferredFocus = offerStreamMenu
                        ? dialog.getButton(AlertDialog.BUTTON_NEUTRAL)
                        : dialog.getButton(AlertDialog.BUTTON_NEGATIVE);
                if (preferredFocus == null) {
                    preferredFocus = dialog.getButton(AlertDialog.BUTTON_NEGATIVE);
                }
                if (preferredFocus != null) {
                    preferredFocus.requestFocus();
                }
            }
            return;
        }
        confirmLeaveStream();
    }

    private void confirmLeaveStream() {
        if (leavingStream || isFinishing() || isDestroyed()) return;
        if (leaveConfirmDialog != null && leaveConfirmDialog.isShowing()) return;
        AlertDialog dialog = com.limelight.utils.ReminderPreferences.confirm(this, R.string.tv_leave_title,
                getText(R.string.tv_leave_title), getText(R.string.tv_leave_message), R.string.stream_disconnect,
                R.string.tv_continue_stream, this::disconnectFromStreamMenu,
                () -> { if (streamView != null) streamView.requestFocus(); });
        leaveConfirmDialog = dialog;
        if (dialog != null) {
            dialog.setOnDismissListener(d -> {
                if (leaveConfirmDialog == dialog) leaveConfirmDialog = null;
            });
            dialog.getButton(AlertDialog.BUTTON_NEGATIVE).requestFocus();
        }
    }

    public static void disconnectBackgroundStream(String session) {
        // BroadcastReceiver callbacks run on the main thread, as do PiP and resume callbacks.
        Game game = activeInstance;
        if (session != null && game != null && session.equals(game.backgroundSession)) {
            game.disconnectFromStreamMenu();
        }
    }

    private void applyCursorSize(int percent) {
        if (touchCursor == null) return;
        int clamped = Math.max(1, Math.min(200, percent));
        touchCursor.setPivotX(0);
        touchCursor.setPivotY(0);
        touchCursor.setScaleX(clamped / 100f);
        touchCursor.setScaleY(clamped / 100f);
    }

    private void showTouchpadSpeedDialog() {
        String[] values = getResources().getStringArray(R.array.touchpad_pointer_speed_values);
        int current = java.util.Arrays.asList(values).indexOf(Integer.toString(prefConfig.touchpadSpeedPercent));
        TouchDialog.positionOnStreamLeft(new TouchDialog(this)
                .setTitle(R.string.touchpad_pointer_speed)
                .setSingleChoiceItems(R.array.touchpad_pointer_speed_labels, current, (dialog, which) -> {
                    prefConfig.touchpadSpeedPercent = Integer.parseInt(values[which]);
                    com.limelight.preferences.HostStreamPreferences.putString(
                            this, currentHostUuid(), PreferenceConfiguration.TOUCHPAD_SPEED_PREF, values[which]);
                    dialog.dismiss();
                }).show(), this);
    }

    private void showVirtualGamepadLayoutDialog() {
        showVirtualPresetManager(VirtualControlPresetStore.Kind.GAMEPAD);
    }

    private void showVirtualKeysLayoutDialog() {
        if (virtualKeyOverlay == null) return;
        showVirtualPresetManager(VirtualControlPresetStore.Kind.KEYS);
    }

    private String currentVirtualPresetData(VirtualControlPresetStore.Kind kind) {
        if (kind == VirtualControlPresetStore.Kind.GAMEPAD) {
            if (virtualController == null) return null;
            try {
                return VirtualControllerLayoutSnapshot.capture(virtualController);
            } catch (JSONException e) {
                return null;
            }
        }
        return virtualKeyOverlay == null ? null : virtualKeyOverlay.captureLayoutSnapshot();
    }

    private String currentVirtualPresetDisplayName(VirtualControlPresetStore.Kind kind) {
        String fallback = kind == VirtualControlPresetStore.Kind.GAMEPAD
                ? VirtualControllerConfigurationLoader.getLayoutPresetName(this)
                : VirtualKeyLayoutStore.getLayoutPresetName(this);
        return VirtualControlPresetStore.getActivePresetName(this, kind, fallback);
    }

    private void finishVirtualLayoutEdits() {
        if (virtualKeyOverlay != null && virtualKeyOverlay.isEditMode()) virtualKeyOverlay.setEditMode(false);
        if (virtualController != null && virtualController.getControllerMode() != VirtualController.ControllerMode.Active) {
            virtualController.startEditingLayout(); // Toggles active editing off and saves the previous preset.
        }
    }

    private void showVirtualPresetManager(VirtualControlPresetStore.Kind kind) {
        finishVirtualLayoutEdits();
        if (kind == VirtualControlPresetStore.Kind.KEYS && virtualKeyOverlay == null) return;
        if (virtualControlsPresetManager != null) {
            virtualControlsPresetManager.dismiss();
        }
        VirtualControlPresetStore.ensureSeeded(this, kind);
        virtualControlsPresetManager = new VirtualControlsPresetManager(this, kind,
                new VirtualControlsPresetManager.Host() {
                    @Override
                    public boolean onPresetSelected(VirtualControlPresetStore.Kind selectedKind,
                                                    VirtualControlPresetStore.Preset preset) {
                        return applyUserVirtualPreset(selectedKind, preset);
                    }

                    @Override
                    public String captureCurrentLayoutData(VirtualControlPresetStore.Kind selectedKind) {
                        return currentVirtualPresetData(selectedKind);
                    }

                    @Override
                    public void onEditLayoutRequested(VirtualControlPresetStore.Kind selectedKind,
                                                      VirtualControlPresetStore.Preset preset) {
                        if (streamMenuOpen) setStreamMenuOpen(false, false);
                        if (selectedKind == VirtualControlPresetStore.Kind.GAMEPAD) {
                            setVirtualGamepadEnabled(true, false);
                            if (virtualController != null) virtualController.startEditingLayout();
                        } else {
                            setVirtualKeysEnabled(true, false);
                            setVirtualKeysEditMode(true);
                        }
                    }

                    @Override
                    public void onImportRequested(VirtualControlPresetStore.Kind selectedKind) {
                        startVirtualPresetImport(selectedKind);
                    }

                    @Override
                    public void onExportRequested(VirtualControlPresetStore.Kind selectedKind,
                                                  VirtualControlPresetStore.Preset preset) {
                        startVirtualPresetExport(selectedKind, preset);
                    }

                    @Override
                    public void onPresetChanged(VirtualControlPresetStore.Kind selectedKind) {
                        updateStreamMenuSettingStates();
                    }

                    @Override
                    public void onDismissed() {
                        virtualControlsPresetManager = null;
                        updateStreamMenuSettingStates();
                    }
                });
        try {
            setStreamMenuOpen(false, false);
            virtualControlsPresetManager.show();
        } catch (RuntimeException e) {
            virtualControlsPresetManager = null;
            showStreamToast("预设初始化失败");
        }
    }

    private void persistActiveVirtualPresetData(VirtualControlPresetStore.Kind kind) {
        String activeId = VirtualControlPresetStore.getActivePresetId(this, kind);
        String data = currentVirtualPresetData(kind);
        if (activeId == null || activeId.isEmpty() || data == null) return;
        try {
            VirtualControlPresetStore.updatePresetData(this, kind, activeId, data);
            updateStreamMenuSettingStates();
        } catch (JSONException e) {
            showStreamToast("保存预设失败：预设内容无效");
        }
    }

    private void showVirtualPresetMessage(String message) {
        if (virtualControlsPresetManager != null && virtualControlsPresetManager.isShowing()) {
            Toast.makeText(this, message, Toast.LENGTH_SHORT).show();
        } else {
            showStreamToast(message);
        }
    }

    private boolean applyUserVirtualPreset(VirtualControlPresetStore.Kind kind,
                                           VirtualControlPresetStore.Preset preset) {
        finishVirtualLayoutEdits();
        try {
            if (kind == VirtualControlPresetStore.Kind.GAMEPAD) {
                setVirtualGamepadEnabled(true, false);
                if (virtualController == null) {
                    showStreamToast("虚拟手柄尚未初始化");
                    return false;
                }
                VirtualControllerLayoutSnapshot.apply(virtualController, this, preset.data);
            } else {
                if (virtualKeyOverlay == null) return false;
                setVirtualKeysEnabled(true, false);
                virtualKeyOverlay.applyLayoutSnapshot(preset.data);
            }
            VirtualControlPresetStore.setActivePresetId(this, kind, preset.id);
            updateStreamMenuSettingStates();
            return true;
        } catch (JSONException e) {
            String message = e.getMessage();
            showStreamToast("应用预设失败：" + ((message == null || message.isEmpty()) ? "预设内容无效" : message));
            return false;
        }
    }

    private void startVirtualPresetImport(VirtualControlPresetStore.Kind kind) {
        pendingPresetImportKind = kind;
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        intent.setType("*/*");
        intent.putExtra(Intent.EXTRA_MIME_TYPES, new String[]{
                "application/json", "text/plain", "application/octet-stream"});
        try {
            suppressDisconnectOnTransientActivity = true;
            startActivityForResult(intent, REQUEST_VIRTUAL_PRESET_IMPORT);
        } catch (Exception e) {
            suppressDisconnectOnTransientActivity = false;
            pendingPresetImportKind = null;
            showStreamToast("无法打开系统文件选择器");
        }
    }

    private void startVirtualPresetExport(VirtualControlPresetStore.Kind kind,
                                          VirtualControlPresetStore.Preset preset) {
        String snapshot = preset != null ? preset.data : currentVirtualPresetData(kind);
        if (snapshot == null) {
            showStreamToast(kind == VirtualControlPresetStore.Kind.GAMEPAD
                    ? "虚拟手柄尚未初始化" : "虚拟按键尚未初始化");
            return;
        }
        String name = preset != null ? preset.name : currentVirtualPresetDisplayName(kind);
        String presetId = preset != null ? preset.id : VirtualControlPresetStore.getActivePresetId(this, kind);
        String json;
        try {
            json = VirtualControlPresetStore.exportJson(kind, name, snapshot);
        } catch (JSONException e) {
            showStreamToast("导出失败：预设内容无效");
            return;
        }
        pendingPresetExportKind = kind;
        pendingPresetExportPresetId = presetId;
        pendingPresetExportName = name;
        pendingPresetExportJson = json;
        Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        intent.setType(VirtualControlPresetStore.MIME_TYPE);
        intent.putExtra(Intent.EXTRA_TITLE,
                VirtualControlPresetStore.suggestedFileName(kind, name));
        try {
            suppressDisconnectOnTransientActivity = true;
            startActivityForResult(intent, REQUEST_VIRTUAL_PRESET_EXPORT);
        } catch (Exception e) {
            suppressDisconnectOnTransientActivity = false;
            clearPendingVirtualPresetExport();
            showStreamToast("无法打开系统文件保存器");
        }
    }

    private void clearPendingVirtualPresetExport() {
        pendingPresetExportKind = null;
        pendingPresetExportPresetId = null;
        pendingPresetExportName = null;
        pendingPresetExportJson = null;
    }

    private void handleVirtualPresetImportResult(int resultCode, Intent data) {
        final VirtualControlPresetStore.Kind kind = pendingPresetImportKind;
        pendingPresetImportKind = null;
        if (resultCode != RESULT_OK || data == null || data.getData() == null) return;
        if (kind == null) {
            showStreamToast("导入失败：无法确定预设类型");
            return;
        }
        final Uri uri = data.getData();
        final int gen = virtualPresetIoGeneration.incrementAndGet();
        final Context appContext = getApplicationContext();
        new Thread(() -> {
            try {
                String text = readVirtualPresetText(uri);
                List<VirtualControlPresetStore.Preset> added =
                        VirtualControlPresetStore.importPresets(appContext, kind, text);
                VirtualControlPresetStore.Preset last = added.get(added.size() - 1);
                runOnUiThread(() -> {
                    if (isFinishing() || isDestroyed() || virtualPresetIoGeneration.get() != gen) {
                        return;
                    }
                    boolean applied = applyUserVirtualPreset(kind, last);
                    if (virtualControlsPresetManager != null) {
                        virtualControlsPresetManager.refreshAfterImport();
                    }
                    if (applied) {
                        showVirtualPresetMessage("已导入 " + added.size() + " 个预设");
                    } else {
                        // The import itself succeeded, so keep the new records visible
                        // even though applying the last one failed.
                        showVirtualPresetMessage("已导入 " + added.size() + " 个预设，但应用失败");
                    }
                });
            } catch (JSONException | IOException | SecurityException e) {
                String message = e.getMessage();
                String finalMsg = "导入失败：" + ((message == null || message.isEmpty()) ? "文件无效" : message);
                runOnUiThread(() -> {
                    if (isFinishing() || isDestroyed() || virtualPresetIoGeneration.get() != gen) {
                        return;
                    }
                    showVirtualPresetMessage(finalMsg);
                });
            }
        }, "piulink-preset-import").start();
    }

    private void handleVirtualPresetExportResult(int resultCode, Intent data) {
        final VirtualControlPresetStore.Kind kind = pendingPresetExportKind;
        final String presetId = pendingPresetExportPresetId;
        final String initialName = pendingPresetExportName;
        final String cachedJson = pendingPresetExportJson;
        clearPendingVirtualPresetExport();
        if (resultCode != RESULT_OK || data == null || data.getData() == null) return;
        if (kind == null || (cachedJson == null && (presetId == null || presetId.isEmpty()))) {
            showStreamToast("导出失败：无法确定预设内容");
            return;
        }
        final Uri uri = data.getData();
        final int gen = virtualPresetIoGeneration.incrementAndGet();
        final Context appContext = getApplicationContext();
        new Thread(() -> {
            try {
                String json = cachedJson;
                String exportName = initialName;
                if (json == null) {
                    VirtualControlPresetStore.Preset target = null;
                    for (VirtualControlPresetStore.Preset p : VirtualControlPresetStore.getPresets(appContext, kind)) {
                        if (p.id.equals(presetId)) {
                            target = p;
                            break;
                        }
                    }
                    if (target == null) {
                        throw new IOException("预设不存在");
                    }
                    exportName = target.name;
                    json = VirtualControlPresetStore.exportJson(kind, target.name, target.data);
                }
                try (OutputStream out = getContentResolver().openOutputStream(uri)) {
                    if (out == null) throw new IOException("无法写入文件");
                    out.write(json.getBytes(StandardCharsets.UTF_8));
                    out.flush();
                }
                final String finalName = exportName != null ? exportName : "";
                runOnUiThread(() -> {
                    if (isFinishing() || isDestroyed() || virtualPresetIoGeneration.get() != gen) {
                        return;
                    }
                    showVirtualPresetMessage("已导出预设「" + finalName + "」");
                });
            } catch (JSONException | IOException | SecurityException e) {
                String message = e.getMessage();
                String finalMsg = "导出失败：" + ((message == null || message.isEmpty()) ? "无法写入文件" : message);
                runOnUiThread(() -> {
                    if (isFinishing() || isDestroyed() || virtualPresetIoGeneration.get() != gen) {
                        return;
                    }
                    showVirtualPresetMessage(finalMsg);
                });
            }
        }, "piulink-preset-export").start();
    }

    private String readVirtualPresetText(Uri uri) throws IOException {
        try (InputStream in = getContentResolver().openInputStream(uri)) {
            if (in == null) throw new IOException("无法读取预设文件");
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            byte[] buffer = new byte[8192];
            int total = 0;
            int read;
            while ((read = in.read(buffer)) != -1) {
                total += read;
                if (total > MAX_VIRTUAL_PRESET_IMPORT_BYTES) {
                    throw new IOException("预设文件过大");
                }
                out.write(buffer, 0, read);
            }
            return new String(out.toByteArray(), StandardCharsets.UTF_8);
        }
    }

    private void showBackgroundDurationDialog() {
        final int[] values = { 5, 15, 30, 60, 0 };
        String[] labels = getResources().getStringArray(R.array.background_stream_duration_names);
        SharedPreferences preferences = android.preference.PreferenceManager
                .getDefaultSharedPreferences(this);
        int current;
        try { current = Integer.parseInt(preferences.getString("list_background_timeout", "15")); }
        catch (NumberFormatException exception) { current = 15; }
        int selected = 1;
        for (int i = 0; i < values.length; i++) if (values[i] == current) selected = i;
        TouchDialog.positionOnStreamLeft(new TouchDialog(this)
                .setTitle(R.string.background_stream_duration)
                .setSingleChoiceItems(labels, selected, (dialog, which) -> {
                    preferences.edit().putString("list_background_timeout",
                            Integer.toString(values[which])).apply();
                    updateStreamMenuSettingStates();
                    dialog.dismiss();
                }).show(), this);
    }

    private void moveOverlayFocus(int direction) {
        shortcutRailController.moveOverlayFocus(direction);
    }

    private void moveStreamMenuHorizontal(int direction) {
        shortcutRailController.moveStreamMenuHorizontal(direction);
    }

    private boolean isRemoteDpadEvent(KeyEvent event) {
        return shortcutRailController.isRemoteDpadEvent(event);
    }

    private boolean handleStreamOverlayNavigation(int keyCode, KeyEvent event) {
        return shortcutRailController.handleStreamOverlayNavigation(keyCode, event);
    }

    private boolean handleStreamOverlayMotionNavigation(MotionEvent event) {
        return shortcutRailController.handleStreamOverlayMotionNavigation(event);
    }

    void releaseActiveShortcutRailChord() {
        shortcutRailController.releaseActiveShortcutRailChord();
    }

    private void sendShortcutModifiers(int owner, byte modifiers, boolean down) {
        shortcutRailController.sendShortcutModifiers(owner, modifiers, down);
    }

    private boolean sendTranslatedShortcutKey(int owner, int androidKeyCode, byte direction) {
        return shortcutRailController.sendTranslatedShortcutKey(owner, androidKeyCode, direction);
    }

    private void updateLocalCursor(boolean enabled) {
        localCursorController.updateLocalCursor(enabled);
    }

    private void restoreHostCursorCapture() {
        localCursorController.restoreHostCursorCapture();
    }

    private void setShortcutRailOpen(boolean open, boolean animate) {
        shortcutRailController.setShortcutRailOpen(open, animate);
    }

    private void updateStreamOverlayScrim() {
        shortcutRailController.updateStreamOverlayScrim();
    }

    private void restoreShortcutRailVisibility() {
        shortcutRailController.restoreShortcutRailVisibility();
    }

    private boolean trySendPenEvent(View view, MotionEvent event) {
        return GameTouchAndPenHelper.trySendPenEvent(streamView, conn, view, event);
    }

    private void sendHighResScroll(short vertical, short horizontal) {
        if (conn == null) return;
        if (vertical != 0) conn.sendMouseHighResScroll(vertical);
        if (horizontal != 0) conn.sendMouseHighResHScroll(horizontal);
    }

    private float getVerticalScrollFactorPx() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            return android.view.ViewConfiguration.get(this).getScaledVerticalScrollFactor();
        }
        return 64f * getResources().getDisplayMetrics().density;
    }

    private float getHorizontalScrollFactorPx() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            return android.view.ViewConfiguration.get(this).getScaledHorizontalScrollFactor();
        }
        return 64f * getResources().getDisplayMetrics().density;
    }

    private boolean trySendTouchEvent(View view, MotionEvent event) {
        return GameTouchAndPenHelper.trySendTouchEvent(streamView, conn, view, event);
    }

    // Returns true if the event was consumed
    // NB: View is only present if called from a view callback
    private boolean handleMotionEvent(View view, MotionEvent event) {
        // Pass through mouse/touch/joystick input if we're not grabbing
        if (!grabbedInput) {
            return false;
        }

        int eventSource = event.getSource();
        int deviceSources = event.getDevice() != null ? event.getDevice().getSources() : 0;
        if ((eventSource & InputDevice.SOURCE_CLASS_JOYSTICK) != 0) {
            int deviceId = event.getDeviceId();
            activeGamepadDeviceIds.add(deviceId);
            neutralizedGamepadDeviceIds.remove(deviceId);
            if (controllerHandler.handleMotionEvent(event)) {
                return true;
            }
        }
        else if ((deviceSources & InputDevice.SOURCE_CLASS_JOYSTICK) != 0 && controllerHandler.tryHandleTouchpadEvent(event)) {
            return true;
        }
        else if ((eventSource & InputDevice.SOURCE_CLASS_POINTER) != 0 ||
                 (eventSource & InputDevice.SOURCE_CLASS_POSITION) != 0 ||
                 event.isFromSource(InputDevice.SOURCE_MOUSE_RELATIVE))
        {
            // This case is for mice and non-finger touch devices
            if (event.isFromSource(InputDevice.SOURCE_MOUSE) ||
                    (eventSource & InputDevice.SOURCE_CLASS_POSITION) != 0 || // SOURCE_TOUCHPAD
                    event.isFromSource(InputDevice.SOURCE_MOUSE_RELATIVE) ||
                    (event.getPointerCount() >= 1 &&
                            (event.getToolType(0) == MotionEvent.TOOL_TYPE_MOUSE ||
                                    event.getToolType(0) == MotionEvent.TOOL_TYPE_STYLUS ||
                                    event.getToolType(0) == MotionEvent.TOOL_TYPE_ERASER)) ||
                    eventSource == 12290) // 12290 = Samsung DeX mode desktop mouse
            {
                if (touchCursorActive) { hideTouchPointer(); inputCaptureProvider.showCursor(); }
                int tool = event.getToolType(0);
                boolean stylus = tool == MotionEvent.TOOL_TYPE_STYLUS || tool == MotionEvent.TOOL_TYPE_ERASER;
                int buttonState = event.getButtonState();
                int changedButtons = buttonState ^ lastButtonState;

                boolean twoFingerSwipe = com.limelight.binding.input.ExternalTrackpadScrollHelper.isTwoFingerSwipeEvent(event);

                // The DeX touchpad on the Fold 4 sends proper right click events using BUTTON_SECONDARY,
                // but doesn't send BUTTON_PRIMARY for a regular click. Instead it sends ACTION_DOWN/UP,
                // so we need to fix that up to look like a sane input event to process it correctly.
                if (eventSource == 12290 && !twoFingerSwipe) {
                    if (event.getActionMasked() == MotionEvent.ACTION_DOWN) {
                        buttonState |= MotionEvent.BUTTON_PRIMARY;
                    }
                    else if (event.getAction() == MotionEvent.ACTION_UP) {
                        buttonState &= ~MotionEvent.BUTTON_PRIMARY;
                    }
                    else {
                        // We may be faking the primary button down from a previous event,
                        // so be sure to add that bit back into the button state.
                        buttonState |= (lastButtonState & MotionEvent.BUTTON_PRIMARY);
                    }

                    changedButtons = buttonState ^ lastButtonState;
                }

                // Ignore mouse input if we're not capturing from our input source
                if (!stylus && !inputCaptureProvider.isCapturingActive()) {
                    relativeMouseMotion.reset();
                    externalTrackpadScroll.reset();
                    // We return true here because otherwise the events may end up causing
                    // Android to synthesize d-pad events.
                    return true;
                }

                // Suppress cursor movement when translating multi-finger trackpad scroll,
                // while still letting mouse button deltas and lastButtonState stay in sync.
                boolean suppressCursorMove = false;
                // Android 14+ delivers uncaptured external trackpad two-finger scroll via
                // CLASSIFICATION_TWO_FINGER_SWIPE touch events rather than ACTION_SCROLL.
                if (twoFingerSwipe) {
                    externalTrackpadScroll.handleTwoFingerSwipe(
                            event,
                            getVerticalScrollFactorPx(),
                            getHorizontalScrollFactorPx(),
                            this::sendHighResScroll);
                    relativeMouseMotion.reset();
                    suppressCursorMove = true;
                }
                // Pointer-captured external touchpads emit raw multi-finger SOURCE_TOUCHPAD
                // events without system gesture recognition; translate two-finger drag to scroll
                // and suppress cursor movement until all fingers lift.
                else if (event.isFromSource(InputDevice.SOURCE_TOUCHPAD)
                        && event.getActionMasked() != MotionEvent.ACTION_SCROLL) {
                    suppressCursorMove = externalTrackpadScroll.handleCapturedTouchpadMotion(
                            event,
                            getVerticalScrollFactorPx(),
                            getHorizontalScrollFactorPx(),
                            this::sendHighResScroll);
                    if (suppressCursorMove) {
                        relativeMouseMotion.reset();
                    }
                }

                // Always update the position before sending any button events. If we're
                // dealing with a stylus without hover support, our position might be
                // significantly different than before.
                if (suppressCursorMove) {
                    // Handled by external trackpad multi-finger scroll above.
                }
                else if (!stylus && inputCaptureProvider.eventHasRelativeMouseAxes(event)) {
                    if (event.getActionMasked() == MotionEvent.ACTION_MOVE ||
                            event.getActionMasked() == MotionEvent.ACTION_HOVER_MOVE) {
                        mouseInputStats.record(event.getHistorySize() > 0 ? event.getHistoricalEventTime(0) :
                                        event.getEventTime(), event.getEventTime(),
                                android.os.SystemClock.uptimeMillis(), event.getHistorySize());
                    }
                    relativeMouseMotion.update(event.getDeviceId(),
                            inputCaptureProvider.getRelativeAxisX(event),
                            inputCaptureProvider.getRelativeAxisY(event));
                    short deltaX = relativeMouseMotion.getX();
                    short deltaY = relativeMouseMotion.getY();

                    if (deltaX != 0 || deltaY != 0) {
                        viewportRelative(deltaX, deltaY, prefConfig.absoluteMouseMode || prefConfig.localCursor);
                        if (prefConfig.absoluteMouseMode || prefConfig.localCursor) {
                            // NB: view may be null, but we can unconditionally use streamView because we don't need to adjust
                            // relative axis deltas for the position of the streamView within the parent's coordinate system.
                            conn.sendMouseMoveAsMousePosition(deltaX, deltaY, (short)streamView.getWidth(), (short)streamView.getHeight());
                        }
                        else {
                            conn.sendMouseMove(deltaX, deltaY);
                        }
                    }
                }
                else if ((eventSource & InputDevice.SOURCE_CLASS_POSITION) != 0) {
                    if (event.getActionMasked() != MotionEvent.ACTION_SCROLL) {
                        // If this input device is not associated with the view itself (like a trackpad),
                        // we'll convert the device-specific coordinates to use to send the cursor position.
                        // This really isn't ideal but it's probably better than nothing.
                        //
                        // Trackpad on newer versions of Android (Oreo and later) should be caught by the
                        // relative axes case above. If we get here, we're on an older version that doesn't
                        // support pointer capture.
                        InputDevice device = event.getDevice();
                        if (device != null) {
                            InputDevice.MotionRange xRange = device.getMotionRange(MotionEvent.AXIS_X, eventSource);
                            InputDevice.MotionRange yRange = device.getMotionRange(MotionEvent.AXIS_Y, eventSource);

                            // All touchpads coordinate planes should start at (0, 0)
                            if (xRange != null && yRange != null && xRange.getMin() == 0 && yRange.getMin() == 0) {
                                int xMax = (int)xRange.getMax();
                                int yMax = (int)yRange.getMax();

                                // Touchpads must be smaller than (65535, 65535)
                                if (xMax <= Short.MAX_VALUE && yMax <= Short.MAX_VALUE) {
                                    conn.sendMousePosition((short)event.getX(), (short)event.getY(),
                                                           (short)xMax, (short)yMax);
                                }
                            }
                        }
                    }
                }
                else if (view != null && trySendPenEvent(view, event)) {
                    // If our host supports pen events, send it directly
                    return true;
                }
                else if (view != null) {
                    // Otherwise send absolute position based on the view for SOURCE_CLASS_POINTER
                    updateMousePosition(view, event);
                }

                if (event.getActionMasked() == MotionEvent.ACTION_SCROLL) {
                    // Send vertical and horizontal high-res scroll packets with fractional accumulation
                    externalTrackpadScroll.handleActionScroll(event, this::sendHighResScroll);
                }

                if ((changedButtons & MotionEvent.BUTTON_PRIMARY) != 0) {
                    if ((buttonState & MotionEvent.BUTTON_PRIMARY) != 0) {
                        if (inputHints != null) inputHints.cancelTap();
                        mousePressedAt = event.getEventTime();
                        mousePressedX = event.getRawX(); mousePressedY = event.getRawY();
                        onLocalMouseButton(MouseButtonPacket.BUTTON_LEFT);
                        conn.sendMouseButtonDown(MouseButtonPacket.BUTTON_LEFT);
                    }
                    else {
                        conn.sendMouseButtonUp(MouseButtonPacket.BUTTON_LEFT);
                        if (stylus && event.getEventTime() - mousePressedAt < 500 &&
                                Math.hypot(event.getRawX() - mousePressedX, event.getRawY() - mousePressedY) < dpToPixels(12)) onRemoteTap();
                    }
                }

                // Mouse secondary or stylus primary is right click (stylus down is left click)
                if ((changedButtons & (MotionEvent.BUTTON_SECONDARY | MotionEvent.BUTTON_STYLUS_PRIMARY)) != 0) {
                    if ((buttonState & (MotionEvent.BUTTON_SECONDARY | MotionEvent.BUTTON_STYLUS_PRIMARY)) != 0) {
                        onLocalMouseButton(MouseButtonPacket.BUTTON_RIGHT);
                        conn.sendMouseButtonDown(MouseButtonPacket.BUTTON_RIGHT);
                    }
                    else {
                        conn.sendMouseButtonUp(MouseButtonPacket.BUTTON_RIGHT);
                    }
                }

                // Mouse tertiary or stylus secondary is middle click
                if ((changedButtons & (MotionEvent.BUTTON_TERTIARY | MotionEvent.BUTTON_STYLUS_SECONDARY)) != 0) {
                    if ((buttonState & (MotionEvent.BUTTON_TERTIARY | MotionEvent.BUTTON_STYLUS_SECONDARY)) != 0) {
                        onLocalMouseButton(MouseButtonPacket.BUTTON_MIDDLE);
                        conn.sendMouseButtonDown(MouseButtonPacket.BUTTON_MIDDLE);
                    }
                    else {
                        conn.sendMouseButtonUp(MouseButtonPacket.BUTTON_MIDDLE);
                    }
                }

                if (prefConfig.mouseNavButtons) {
                    if ((changedButtons & MotionEvent.BUTTON_BACK) != 0) {
                        if ((buttonState & MotionEvent.BUTTON_BACK) != 0) {
                            conn.sendMouseButtonDown(MouseButtonPacket.BUTTON_X1);
                        }
                        else {
                            conn.sendMouseButtonUp(MouseButtonPacket.BUTTON_X1);
                        }
                    }

                    if ((changedButtons & MotionEvent.BUTTON_FORWARD) != 0) {
                        if ((buttonState & MotionEvent.BUTTON_FORWARD) != 0) {
                            conn.sendMouseButtonDown(MouseButtonPacket.BUTTON_X2);
                        }
                        else {
                            conn.sendMouseButtonUp(MouseButtonPacket.BUTTON_X2);
                        }
                    }
                }

                // Handle stylus presses
                if (event.getPointerCount() == 1 && event.getActionIndex() == 0) {
                    if (event.getActionMasked() == MotionEvent.ACTION_DOWN) {
                        if (event.getToolType(0) == MotionEvent.TOOL_TYPE_STYLUS) {
                            lastAbsTouchDownTime = event.getEventTime();
                            lastAbsTouchDownX = event.getX(0);
                            lastAbsTouchDownY = event.getY(0);

                            // Stylus is left click
                            conn.sendMouseButtonDown(MouseButtonPacket.BUTTON_LEFT);
                        } else if (event.getToolType(0) == MotionEvent.TOOL_TYPE_ERASER) {
                            lastAbsTouchDownTime = event.getEventTime();
                            lastAbsTouchDownX = event.getX(0);
                            lastAbsTouchDownY = event.getY(0);

                            // Eraser is right click
                            conn.sendMouseButtonDown(MouseButtonPacket.BUTTON_RIGHT);
                        }
                    }
                    else if (event.getActionMasked() == MotionEvent.ACTION_UP || event.getActionMasked() == MotionEvent.ACTION_CANCEL) {
                        if (event.getToolType(0) == MotionEvent.TOOL_TYPE_STYLUS) {
                            lastAbsTouchUpTime = event.getEventTime();
                            lastAbsTouchUpX = event.getX(0);
                            lastAbsTouchUpY = event.getY(0);

                            // Stylus is left click
                            conn.sendMouseButtonUp(MouseButtonPacket.BUTTON_LEFT);
                        } else if (event.getToolType(0) == MotionEvent.TOOL_TYPE_ERASER) {
                            lastAbsTouchUpTime = event.getEventTime();
                            lastAbsTouchUpX = event.getX(0);
                            lastAbsTouchUpY = event.getY(0);

                            // Eraser is right click
                            conn.sendMouseButtonUp(MouseButtonPacket.BUTTON_RIGHT);
                        }
                    }
                }

                lastButtonState = buttonState;
            }
            // This case is for fingers
            else
            {
                if (virtualController != null &&
                        (virtualController.getControllerMode() == VirtualController.ControllerMode.MoveButtons ||
                         virtualController.getControllerMode() == VirtualController.ControllerMode.ResizeButtons)) {
                    // Ignore presses when the virtual controller is being configured
                    return true;
                }

                // If this is the parent view, we'll offset our coordinates to appear as if they
                // are relative to the StreamView like our StreamView touch events are.
                float xOffset, yOffset;
                if (view != streamView && !prefConfig.touchscreenTrackpad) {
                    xOffset = -streamView.getX();
                    yOffset = -streamView.getY();
                }
                else {
                    xOffset = 0.f;
                    yOffset = 0.f;
                }

                int actionIndex = event.getActionIndex();

                int eventX = (int)(event.getX(actionIndex) + xOffset);
                int eventY = (int)(event.getY(actionIndex) + yOffset);

                // In direct touch mode, ignore a new single-finger gesture starting in the
                // letterbox margin outside streamView's rendered video bounds, consuming its
                // subsequent MOVE/UP/CANCEL events so they cannot trigger a phantom click.
                // Drags that started inside and multi-touch gestures continue unaffected.
                int actionMasked = event.getActionMasked();
                if (actionMasked == MotionEvent.ACTION_DOWN) {
                    ignoringLetterboxGesture = false;
                    if (!prefConfig.touchscreenTrackpad
                            && event.getPointerCount() == 1
                            && streamView != null
                            && streamView.getWidth() > 0 && streamView.getHeight() > 0) {
                        float boundW = (view == streamView)
                                ? streamView.getWidth()
                                : streamView.getWidth() * streamView.getScaleX();
                        float boundH = (view == streamView)
                                ? streamView.getHeight()
                                : streamView.getHeight() * streamView.getScaleY();
                        if (eventX < 0 || eventY < 0 || eventX >= boundW || eventY >= boundH) {
                            ignoringLetterboxGesture = true;
                            return true;
                        }
                    }
                } else if (ignoringLetterboxGesture) {
                    if (actionMasked == MotionEvent.ACTION_POINTER_DOWN) {
                        ignoringLetterboxGesture = false;
                    } else if (actionMasked == MotionEvent.ACTION_MOVE) {
                        return true;
                    } else if (actionMasked == MotionEvent.ACTION_UP
                            || actionMasked == MotionEvent.ACTION_CANCEL) {
                        ignoringLetterboxGesture = false;
                        return true;
                    }
                }

                if (!prefConfig.touchscreenTrackpad && prefConfig.nativeMultiTouch && trySendTouchEvent(view, event)) {
                    // If this host supports touch events and native multi-touch is enabled,
                    // send it directly as a touch event.
                    return true;
                }

                TouchContext context = getTouchContext(actionIndex);
                if (context == null) {
                    return false;
                }

                switch (event.getActionMasked())
                {
                case MotionEvent.ACTION_POINTER_DOWN:
                case MotionEvent.ACTION_DOWN:
                    for (TouchContext touchContext : touchContextMap) {
                        touchContext.setPointerCount(event.getPointerCount());
                    }
                    context.touchDownEvent(eventX, eventY, event.getEventTime(), true);
                    break;
                case MotionEvent.ACTION_POINTER_UP:
                case MotionEvent.ACTION_UP:
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && (event.getFlags() & MotionEvent.FLAG_CANCELED) != 0) {
                        context.cancelTouch();
                    }
                    else {
                        context.touchUpEvent(eventX, eventY, event.getEventTime());
                    }

                    for (TouchContext touchContext : touchContextMap) {
                        touchContext.setPointerCount(event.getPointerCount() - 1);
                    }
                    if (actionIndex == 0 && event.getPointerCount() > 1 && !context.isCancelled()) {
                        // The original secondary touch now becomes primary
                        context.touchDownEvent(
                                (int)(event.getX(1) + xOffset),
                                (int)(event.getY(1) + yOffset),
                                event.getEventTime(), false);
                    }
                    break;
                case MotionEvent.ACTION_MOVE:
                    // ACTION_MOVE is special because it always has actionIndex == 0
                    // We'll call the move handlers for all indexes manually
                    touchInputStats.record(event.getHistorySize() > 0 ? event.getHistoricalEventTime(0) :
                                    event.getEventTime(), event.getEventTime(),
                            android.os.SystemClock.uptimeMillis(), event.getHistorySize());

                    // First process the historical events
                    for (int i = 0; i < event.getHistorySize(); i++) {
                        for (TouchContext aTouchContextMap : touchContextMap) {
                            if (aTouchContextMap.getActionIndex() < event.getPointerCount())
                            {
                                aTouchContextMap.touchMoveEvent(
                                        (int)(event.getHistoricalX(aTouchContextMap.getActionIndex(), i) + xOffset),
                                        (int)(event.getHistoricalY(aTouchContextMap.getActionIndex(), i) + yOffset),
                                        event.getHistoricalEventTime(i));
                            }
                        }
                    }

                    // Now process the current values
                    for (TouchContext aTouchContextMap : touchContextMap) {
                        if (aTouchContextMap.getActionIndex() < event.getPointerCount())
                        {
                            aTouchContextMap.touchMoveEvent(
                                    (int)(event.getX(aTouchContextMap.getActionIndex()) + xOffset),
                                    (int)(event.getY(aTouchContextMap.getActionIndex()) + yOffset),
                                    event.getEventTime());
                        }
                    }
                    break;
                case MotionEvent.ACTION_CANCEL:
                    for (TouchContext aTouchContext : touchContextMap) {
                        aTouchContext.cancelTouch();
                        aTouchContext.setPointerCount(0);
                    }
                    break;
                default:
                    return false;
                }
            }

            // Handled a known source
            return true;
        }

        // Unknown class
        return false;
    }

    void neutralizeRemoteGamepads() {
        clearBottomStickyModifiers();
        if (virtualController != null) virtualController.resetInputState();
        if (controllerHandler != null) controllerHandler.neutralizeAllDevices();
    }

    void neutralizeRemoteGamepad(int deviceId, int source) {
        if (controllerHandler == null || !grabbedInput) return;
        if (!neutralizedGamepadDeviceIds.add(deviceId)) return;
        activeGamepadDeviceIds.add(deviceId);
        controllerHandler.neutralizeDevice(deviceId);
    }

    void onOverlayFocusChanged() {
        if (shortcutRailController != null) {
            shortcutRailController.resetOverlayHatState();
        }
        if (!streamMenuOpen && !shortcutRailOpen) {
            neutralizedGamepadDeviceIds.clear();
        }
    }

    @Override
    public boolean onGenericMotionEvent(MotionEvent event) {
        if (handleStreamOverlayMotionNavigation(event)) return true;
        return handleMotionEvent(null, event) || super.onGenericMotionEvent(event);

    }

    private void updateMousePosition(View touchedView, MotionEvent event) {
        // X and Y are already relative to the provided view object
        float eventX, eventY;

        // For our StreamView itself, we can use the coordinates unmodified.
        if (touchedView == streamView) {
            eventX = event.getX(0);
            eventY = event.getY(0);
        }
        else {
            // For the containing background view, we must subtract the origin
            // of the StreamView to get video-relative coordinates.
            float[] normalized = GameTouchAndPenHelper.getStreamViewRelativeNormalizedXY(
                    streamView, touchedView, event, 0);
            eventX = normalized[0] * streamView.getWidth();
            eventY = normalized[1] * streamView.getHeight();
        }

        if (event.getPointerCount() == 1 && event.getActionIndex() == 0 &&
                (event.getToolType(0) == MotionEvent.TOOL_TYPE_ERASER ||
                event.getToolType(0) == MotionEvent.TOOL_TYPE_STYLUS))
        {
            switch (event.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                case MotionEvent.ACTION_HOVER_ENTER:
                case MotionEvent.ACTION_HOVER_EXIT:
                case MotionEvent.ACTION_HOVER_MOVE:
                    if (event.getEventTime() - lastAbsTouchUpTime <= STYLUS_UP_DEAD_ZONE_DELAY &&
                            Math.sqrt(Math.pow(eventX - lastAbsTouchUpX, 2) + Math.pow(eventY - lastAbsTouchUpY, 2)) <= STYLUS_UP_DEAD_ZONE_RADIUS) {
                        // Enforce a small deadzone between touch up and hover or touch down to allow more precise double-clicking
                        return;
                    }
                    break;

                case MotionEvent.ACTION_MOVE:
                case MotionEvent.ACTION_UP:
                    if (event.getEventTime() - lastAbsTouchDownTime <= STYLUS_DOWN_DEAD_ZONE_DELAY &&
                            Math.sqrt(Math.pow(eventX - lastAbsTouchDownX, 2) + Math.pow(eventY - lastAbsTouchDownY, 2)) <= STYLUS_DOWN_DEAD_ZONE_RADIUS) {
                        // Enforce a small deadzone between touch down and move or touch up to allow more precise double-clicking
                        return;
                    }
                    break;
            }
        }

        // We may get values slightly outside our view region on ACTION_HOVER_ENTER and ACTION_HOVER_EXIT.
        // Normalize these to the view size. We can't just drop them because we won't always get an event
        // right at the boundary of the view, so dropping them would result in our cursor never really
        // reaching the sides of the screen.
        eventX = Math.min(Math.max(eventX, 0), streamView.getWidth());
        eventY = Math.min(Math.max(eventY, 0), streamView.getHeight());

        int tool = event.getToolType(0);
        if (tool != MotionEvent.TOOL_TYPE_STYLUS && tool != MotionEvent.TOOL_TYPE_ERASER) {
            viewportAbsolute((int)eventX, (int)eventY);
        }
        conn.sendMousePosition((short)eventX, (short)eventY, (short)streamView.getWidth(), (short)streamView.getHeight());
    }

    @Override
    public boolean onGenericMotion(View view, MotionEvent event) {
        // A listener attached directly to StreamView runs before Activity.onGenericMotionEvent().
        // Handle overlay HAT navigation here before ControllerHandler consumes the event.
        if (handleStreamOverlayMotionNavigation(event)) return true;
        return handleMotionEvent(view, event);
    }

    private boolean isOutsideDirectTouchStreamBounds(View view, MotionEvent event) {
        if (prefConfig == null || prefConfig.touchscreenTrackpad
                || event.getPointerCount() != 1
                || streamView == null
                || streamView.getWidth() <= 0 || streamView.getHeight() <= 0) {
            return false;
        }
        float xOffset = (view != streamView) ? -streamView.getX() : 0f;
        float yOffset = (view != streamView) ? -streamView.getY() : 0f;
        int actionIndex = event.getActionIndex();
        float eventX = event.getX(actionIndex) + xOffset;
        float eventY = event.getY(actionIndex) + yOffset;
        float boundW = (view == streamView)
                ? streamView.getWidth()
                : streamView.getWidth() * streamView.getScaleX();
        float boundH = (view == streamView)
                ? streamView.getHeight()
                : streamView.getHeight() * streamView.getScaleY();
        return eventX < 0f || eventY < 0f || eventX >= boundW || eventY >= boundH;
    }

    @SuppressLint("ClickableViewAccessibility")
    @Override
    public boolean onTouch(View view, MotionEvent event) {
        int touchActionMasked = event.getActionMasked();
        if (touchActionMasked == MotionEvent.ACTION_UP
                || touchActionMasked == MotionEvent.ACTION_CANCEL
                || !isOutsideDirectTouchStreamBounds(view, event)) {
            updateGestureHint(event);
        }
        if (event.getAction() == MotionEvent.ACTION_DOWN) {
            // Tell the OS not to buffer input events for us
            //
            // NB: This is still needed even when we call the newer requestUnbufferedDispatch()!
            view.requestUnbufferedDispatch(event);


        }

        if (com.limelight.binding.input.ExternalTrackpadScrollHelper.isTwoFingerSwipeEvent(event)) {
            return handleMotionEvent(view, event);
        }

        if (gameLookMode && event.getPointerCount() > 0
                && event.getToolType(0) == MotionEvent.TOOL_TYPE_FINGER
                && (virtualKeyOverlay == null || !virtualKeyOverlay.isEditMode())
                && (virtualController == null
                    || (virtualController.getControllerMode() != VirtualController.ControllerMode.MoveButtons
                        && virtualController.getControllerMode() != VirtualController.ControllerMode.ResizeButtons))) {
            return handleGameLookTouch(event);
        }
        if (handlePinch(view, event)) return true;
        if (event.getToolType(0) == MotionEvent.TOOL_TYPE_FINGER &&
                (viewport.scale != 1f || viewport.x != 0f || viewport.y != 0f)) {
            // The trackpad needs stable physical deltas while the viewport pans. Direct
            // touches (including their history) must map back into the video instead.
            MotionEvent mapped = MotionEvent.obtain(event);
            try {
                if (prefConfig.touchscreenTrackpad && view == streamView) {
                    mapped.transform(streamView.getMatrix());
                    mapped.offsetLocation(streamView.getLeft(), streamView.getTop());
                } else if (!prefConfig.touchscreenTrackpad && view != streamView) {
                    mapped.offsetLocation(view.getX()-streamView.getX(), view.getY()-streamView.getY());
                    android.graphics.Matrix inverse = new android.graphics.Matrix();
                    inverse.setScale(1f/viewport.scale, 1f/viewport.scale);
                    mapped.transform(inverse);
                    view = streamView;
                }
                return handleMotionEvent(view, mapped);
            } finally { mapped.recycle(); }
        }
        return handleMotionEvent(view, event);
    }

    @Override
    public boolean dispatchTouchEvent(MotionEvent event) {
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_DOWN) {
            if (inputHints != null) inputHints.cancelTap();
            consumeOverlayGesture = false;
        }
        if (consumeOverlayGesture) {
            if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) consumeOverlayGesture = false;
            return true;
        }
        if (action == MotionEvent.ACTION_DOWN
                && !com.limelight.binding.input.ExternalTrackpadScrollHelper.isTwoFingerSwipeEvent(event)) {
            boolean openRight = !isHidingOverlays && containsRawPoint(shortcutRailTrigger, event.getRawX(), event.getRawY());
            boolean touchLeftHandle = !isHidingOverlays && containsRawPoint(streamMenuHandle, event.getRawX(), event.getRawY());
            if (openRight) {
                setShortcutRailOpen(!shortcutRailOpen, true);
            } else if (touchLeftHandle) {
                // Let streamMenuHandle's OnTouchListener handle both vertical drag and tap-to-open.
                return super.dispatchTouchEvent(event);
            } else if (streamMenuOpen && containsRawPoint(rightDockContainer(), event.getRawX(), event.getRawY())) {
                // The clicked action owns the menu transition. Closing it on
                // ACTION_DOWN would make the menu toggle open it again on UP.
                return super.dispatchTouchEvent(event);
            } else if (shortcutRailOpen && isTouchOutside(event, shortcutRail, shortcutRailHandle)) {
                releaseActiveShortcutRailChord();
                setShortcutRailOpen(false, true);
            } else if (streamMenuOpen && isTouchOutside(event, streamMenuPanel, streamMenuHandle)) {
                setStreamMenuOpen(false, true);
            } else {
                return super.dispatchTouchEvent(event);
            }
            if (!streamMenuOpen && !shortcutRailOpen) streamView.requestFocus();
            consumeOverlayGesture = true;
            return true;
        }
        return super.dispatchTouchEvent(event);
    }

    private static boolean isTouchOutside(MotionEvent event, View panel, View handle) {
        return !containsRawPoint(panel, event.getRawX(), event.getRawY()) &&
                !containsRawPoint(handle, event.getRawX(), event.getRawY());
    }

    private static boolean containsRawPoint(View view, float rawX, float rawY) {
        if (view == null || !view.isShown()) return false;
        int[] location = new int[2];
        view.getLocationOnScreen(location);
        return rawX >= location[0] && rawX < location[0] + view.getWidth() &&
                rawY >= location[1] && rawY < location[1] + view.getHeight();
    }

    @Override
    public void stageStarting(final String stage) {
        if (connectionStartedAt == 0) connectionStartedAt = SystemClock.elapsedRealtime();
        stageStartedAt = SystemClock.elapsedRealtime();
        LimeLog.info("PiuLink connection stage starting: " + stage);
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                if (spinner != null) {
                    spinner.setMessage(getString(R.string.connection_progress_detail,
                            getString(connectionRouteLabel), stage));
                }
            }
        });
    }

    @Override
    public void stageComplete(String stage) {
        LimeLog.info("PiuLink connection stage completed: " + stage + " in " +
                (SystemClock.elapsedRealtime() - stageStartedAt) + " ms");
    }

    private void stopConnection() {
        stopConnection(null);
    }

    void stopConnection(Runnable afterStopped) {
        stopConnection(afterStopped, false);
    }

    boolean leavingStream;

    static int inputSources(KeyEvent event) {
        InputDevice device = event.getDevice();
        return event.getSource() | (device == null ? 0 : device.getSources());
    }

    private boolean dispatchTvStreamKey(KeyEvent event) {
        int code = event.getKeyCode();
        boolean down = event.getAction() == KeyEvent.ACTION_DOWN;
        boolean up = event.getAction() == KeyEvent.ACTION_UP;
        if (tvKeys.ownsFollowup(event.getDeviceId(), code, event.getDownTime(), up)) return true;
        if (!connected || leavingStream || (!down && !up)) return false;
        int sources = inputSources(event);
        boolean east = TvStreamKeys.east(code, event.getScanCode(), sources);
        boolean overlay = streamMenuOpen || shortcutRailOpen;
        if (!overlay && east) {
            if (canSendRemoteText()) {
                KeyEvent button = code == KeyEvent.KEYCODE_BUTTON_B ? event : new KeyEvent(
                        event.getDownTime(), event.getEventTime(), event.getAction(), KeyEvent.KEYCODE_BUTTON_B,
                        event.getRepeatCount(), event.getMetaState(), event.getDeviceId(), event.getScanCode(),
                        event.getFlags(), event.getSource());
                if (down) controllerHandler.handleButtonDown(button);
                else controllerHandler.handleButtonUp(button);
            }
            return true;
        }
        if (!overlay && code == KeyEvent.KEYCODE_BACK && !TvStreamKeys.controller(sources)
                && !event.isFromSource(InputDevice.SOURCE_MOUSE)
                && !event.isFromSource(InputDevice.SOURCE_MOUSE_RELATIVE)) {
            if (down) {
                if (event.getRepeatCount() == 0) {
                    tvBackLongPressConsumed = false;
                } else if (!tvBackLongPressConsumed && ((event.getFlags() & KeyEvent.FLAG_LONG_PRESS) != 0
                        || (event.getEventTime() - event.getDownTime()) >= ViewConfiguration.getLongPressTimeout())) {
                    tvBackLongPressConsumed = true;
                    showStreamMenu();
                }
            } else if (up) {
                boolean consumedByLongPress = tvBackLongPressConsumed;
                tvBackLongPressConsumed = false;
                if (!consumedByLongPress && !event.isCanceled()) {
                    confirmTvLeave(true);
                }
            }
            return true;
        }
        boolean navigation = code >= KeyEvent.KEYCODE_DPAD_UP && code <= KeyEvent.KEYCODE_DPAD_CENTER;
        boolean activation = code == KeyEvent.KEYCODE_BUTTON_A || code == KeyEvent.KEYCODE_ENTER
                || code == KeyEvent.KEYCODE_NUMPAD_ENTER;
        if (down && event.getRepeatCount() == 0 && overlay &&
                (east || code == KeyEvent.KEYCODE_BACK || activation || navigation)) {
            tvKeys.ownDown(event.getDeviceId(), code, event.getDownTime());
        }
        return false;
    }

    private boolean handleTvMenuKey(KeyEvent event) {
        if (!television || event.getKeyCode() != KeyEvent.KEYCODE_MENU ||
                TvStreamKeys.controller(inputSources(event)) || !connected || leavingStream) return false;
        if (event.getAction() == KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0) {
            if (shortcutRailOpen) {
                releaseActiveShortcutRailChord();
                setShortcutRailOpen(false, false);
            }
            setStreamMenuOpen(!streamMenuOpen, true);
            if (!streamMenuOpen) streamView.requestFocus();
        }
        return true;
    }

    @Override
    public void onBackPressed() {
        if (virtualControlsPresetManager != null && virtualControlsPresetManager.isShowing()) {
            virtualControlsPresetManager.dismiss();
            return;
        }
        if (virtualKeyOverlay != null && virtualKeyOverlay.isEditMode()) {
            virtualKeyOverlay.setEditMode(false);
            updateStreamMenuSettingStates();
            return;
        }
        if (pcKeyboardVisible()) {
            hidePcKeyboard();
            return;
        }
        if (streamMenuOpen) {
            setStreamMenuOpen(false, true);
            streamView.requestFocus();
            return;
        }
        if (shortcutRailOpen) {
            releaseActiveShortcutRailChord();
            setShortcutRailOpen(false, true);
            streamView.requestFocus();
            return;
        }
        if (television && connected && !leavingStream) {
            confirmTvLeave(true);
            return;
        }
        if (!television && connected && !leavingStream) {
            boolean leftHidden = StreamLayout.leftHandleHidden(layoutPrefs);
            boolean handleNotVisible = streamMenuHandle != null
                    && streamMenuHandle.getVisibility() != View.VISIBLE;
            if (leftHidden || handleNotVisible) {
                if (isHidingOverlays && !inPictureInPicture()) {
                    isHidingOverlays = false;
                }
                if (leftHidden) {
                    layoutPrefs.edit().putBoolean(StreamLayout.LEFT_HANDLE_HIDDEN, false).apply();
                    if (leftFloatingBallChip != null) {
                        leftFloatingBallChip.setActive(true);
                    }
                    showStreamToast("已恢复悬浮球并打开菜单");
                }
                showStreamMenu();
                return;
            }
            confirmLeaveStream();
            return;
        }
        // Cleanup may already be running or stalled. It must never keep the stream Activity
        // visible after the user explicitly asks to leave.
        if (leavingStream) {
            LimeLog.info("Back/B received while cleanup is active; forcing Activity finish");
            finish();
            return;
        }
        leavingStream = true;
        reconnectHandler.removeCallbacksAndMessages(null);
        if (inviteRecoveryWorker != null) inviteRecoveryWorker.interrupt();
        final Runnable quit = pendingReconnectQuit;
        pendingReconnectQuit = null;
        if (!connecting && !connected && quit != null && !television && !isFinishing()
                && !isDestroyed() && !inPictureInPicture()) {
            reconnectQuitDialog = new AlertDialog.Builder(this)
                    .setMessage(R.string.reconnect_quit_confirm)
                    .setNegativeButton(R.string.reconnect_leave_only, (dialog, which) -> finish())
                    .setOnCancelListener(dialog -> finish())
                    .setPositiveButton(R.string.reconnect_quit_host, (dialog, which) -> {
                        if (!isFinishing() && !isDestroyed()) {
                            new Thread(quit, "PiuLinkReconnectQuit").start();
                        }
                        finish();
                    }).show();
            return;
        }
        if (connecting || connected) {
            displayedFailureDialog = true;
            setInputGrabState(false);
            Toast.makeText(this, "正在断开串流…", Toast.LENGTH_SHORT).show();
            LimeLog.info("Leaving stream with Back/B; finishing Activity before connection cleanup");
            stopConnection(null, !television);
            finish();
        } else {
            finish();
        }
    }

    private void stopConnection(Runnable afterStopped, boolean endSession) {
        stopConnection(afterStopped, endSession, true);
    }

    private void stopConnection(Runnable afterStopped, boolean endSession, boolean reuseDisplayLease) {
        runOnUiThread(this::stopRemoteMicrophone);
        if (connecting || connected) {
            final boolean quitOwnedSession = endSession;
            final String hostUuid = getIntent().getStringExtra(EXTRA_PC_UUID);
            restoreHostCursorCapture();
            releaseForwardedKeys();
            if (streamView != null) streamView.invalidateInputSession();
            connecting = connected = false;
            runOnUiThread(() -> {
                if (virtualKeyOverlay != null) virtualKeyOverlay.releaseAllInputs();
                if (gyroMouseController != null) gyroMouseController.stop();
                syncKeyboardOwner();
                updateInputHints();
            });
            autoBitrateHandler.removeCallbacks(contentAdaptiveControlRetry);
            if (!isDestroyed() && !isFinishing()) {
                updatePipAutoEnter();
            } else {
                autoEnterPip = false;
            }

            controllerHandler.stop();

            // Update GameManager state to indicate we're no longer in game
            UiHelper.notifyStreamEnded(this);

            // Stop may take a few hundred ms to do some network I/O to tell
            // the server we're going away and clean up. Let it run in a separate
            // thread to keep things smooth for the UI. Inside moonlight-common,
            // we prevent another thread from starting a connection before and
            // during the process of stopping this one.
            new Thread() {
                public void run() {
                    boolean switching = quitOwnedSession && afterStopped != null;
                    boolean handoff = switching && reuseDisplayLease && com.limelight.piulink.MonitorSelection.beginSwitch(
                            Game.this, getIntent().getStringExtra(EXTRA_HOST), getIntent().getStringExtra(EXTRA_DISPLAY_PREPARATION));
                    conn.stop(quitOwnedSession);
                    if (quitOwnedSession && (!switching || !handoff)) {
                        // Release the display preparation lease immediately when ending the session
                        // (or when a switch handoff failed) so the Host restores defaults promptly.
                        com.limelight.piulink.MonitorSelection.release(Game.this, getIntent().getStringExtra(EXTRA_HOST),
                                getIntent().getStringExtra(EXTRA_DISPLAY_PREPARATION));
                    }
                    if (quitOwnedSession && hostUuid != null) {
                        // The library can resume while the Host is still processing our quit.
                        runOnUiThread(() -> ((PiuLinkApplication) getApplication()).refreshRunningAppForHost(hostUuid));
                    }
                    if (afterStopped != null) runOnUiThread(afterStopped);
                }
            }.start();
        } else if (afterStopped != null) {
            runOnUiThread(afterStopped);
        }
    }

    @Override
    public void launchFailed(String appName, Exception failure) {
        String serverMessage = null;
        int code = 0;
        if (failure instanceof com.limelight.nvstream.http.HostHttpResponseException) {
            com.limelight.nvstream.http.HostHttpResponseException hostErr =
                    (com.limelight.nvstream.http.HostHttpResponseException) failure;
            code = hostErr.getErrorCode();
            serverMessage = hostErr.getErrorMessage();
        }
        String reason = DiagnosticReport.connectionReason(failure);
        String failureDetail = serverMessage != null && !serverMessage.isEmpty()
                ? "http=" + code + " " + serverMessage
                : (failure != null ? failure.getMessage() : null);
        DiagnosticReport.connection(this, "stream", reason, code,
                failure != null ? failure.getClass().getSimpleName() : null, failureDetail);
        int mapped403Detail = code == 403 ? resolveHttp403DetailRes(serverMessage) : 0;
        int detail = code == 403
                ? (mapped403Detail != 0 ? mapped403Detail : R.string.stream_launch_rejected_403)
                : switch (reason) {
            case "rejected" -> R.string.stream_launch_rejected;
            case "unreachable" -> R.string.stream_launch_disconnected;
            case "timeout" -> R.string.stream_launch_timeout;
            case "dns" -> R.string.error_unknown_host;
            case "tls" -> R.string.stream_launch_tls;
            default -> R.string.stream_launch_unconfirmed;
        };
        String detailText = getString(detail);
        if (mapped403Detail != 0) {
            // Structured 403 reason is already mapped to a targeted user-facing action;
            // do not append the generic re-pair hint.
            if (serverMessage != null && !serverMessage.trim().isEmpty()) {
                detailText = detailText + "\n\n(" + serverMessage.trim() + ")";
            }
        } else if (serverMessage != null && !serverMessage.trim().isEmpty()) {
            detailText = serverMessage.trim() + "\n\n" + detailText;
        } else if (code != 403 && failure != null && failure.getMessage() != null && !failure.getMessage().trim().isEmpty()) {
            detailText = failure.getMessage().trim() + "\n\n" + detailText;
        }
        if (code == 403 && mapped403Detail == R.string.stream_launch_rejected_403_unauthenticated) {
            String pcUuid = getIntent().getStringExtra(EXTRA_PC_UUID);
            com.limelight.computers.ComputerManagerService.clearPairingForComputer(pcUuid);
        }
        int actionLabelRes = 0;
        Runnable onAction = null;
        if (code == 403 && (mapped403Detail == R.string.stream_launch_rejected_403_unauthenticated || mapped403Detail == 0)) {
            final String pcUuid = getIntent().getStringExtra(EXTRA_PC_UUID);
            if (pcUuid != null && !pcUuid.trim().isEmpty()) {
                actionLabelRes = R.string.re_pair_computer;
                onAction = () -> {
                    com.limelight.computers.ComputerManagerService.clearPairingForComputer(pcUuid);
                    PcView.requestRepair(pcUuid);
                };
            }
        }
        showStageFailure(appName, 0, code, detailText, actionLabelRes, onAction);
    }

    private static int resolveHttp403DetailRes(String serverMessage) {
        if (serverMessage == null) {
            return 0;
        }
        String lower = serverMessage.trim().toLowerCase(java.util.Locale.ROOT);
        if (lower.isEmpty()) {
            return 0;
        }
        if (lower.contains("not authenticated") || lower.contains("unauthenticated")) {
            return R.string.stream_launch_rejected_403_unauthenticated;
        }
        if (lower.contains("launch permit and display preparation") || lower.contains("launch_gate_not_ready")) {
            return R.string.stream_launch_rejected_403_gate_not_ready;
        }
        if (lower.contains("launch permit") || lower.contains("launch_permit_missing")) {
            return R.string.stream_launch_rejected_403_permit_missing;
        }
        if (lower.contains("display preparation") || lower.contains("display_not_prepared")) {
            return R.string.stream_launch_rejected_403_display_not_prepared;
        }
        return 0;
    }

    @Override
    public void stageFailed(final String stage, final int portFlags, final int errorCode) {
        DiagnosticReport.connection(this, DiagnosticReport.streamStage(stage), DiagnosticReport.streamReason(errorCode), errorCode);
        showStageFailure(stage, portFlags, errorCode, null);
    }

    private void showStageFailure(String stage, int portFlags, int errorCode, String detail) {
        showStageFailure(stage, portFlags, errorCode, detail, 0, null);
    }

    private void showStageFailure(String stage, int portFlags, int errorCode, String detail,
                                  int actionLabelRes, Runnable onAction) {
        // Perform a connection test if the failure could be due to a blocked port
        // This does network I/O, so don't do it on the main thread.
        final boolean privatePeerPath = NetHelper.isActiveNetworkVpn(this) ||
                NetHelper.isPrivateHostAddress(getIntent().getStringExtra(EXTRA_HOST));
        final int portTestResult = privatePeerPath || portFlags == 0
                ? MoonBridge.ML_TEST_RESULT_INCONCLUSIVE
                : MoonBridge.testClientConnectivity(ServerHelper.CONNECTION_TEST_SERVER, 443, portFlags);

        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                if (spinner != null) {
                    spinner.dismiss();
                    spinner = null;
                }
                if (virtualKeyOverlay != null) {
                    virtualKeyOverlay.releaseAllInputs();
                }

                if (!displayedFailureDialog) {
                    displayedFailureDialog = true;
                    LimeLog.severe(stage + " failed: " + errorCode);

                    if (television && privatePeerPath && errorCode == -1 && "RTSP handshake".equals(stage)) {
                        int priorAttempts = getIntent().getIntExtra(EXTRA_P2P_RECONNECT_ATTEMPT, 0);
                        showTvReconnect(priorAttempts == 0, R.string.tv_handshake_retry, priorAttempts);
                        return;
                    }

                    int reconnectAttempt = getIntent().getIntExtra(EXTRA_P2P_RECONNECT_ATTEMPT, 0);
                    boolean exiting = isFinishing() || leavingStream || streamPageStopped;
                    if (!television && detail == null &&
                            P2pReconnectPolicy.shouldRetry(errorCode, privatePeerPath, reconnectAttempt, exiting)) {
                        long delayMs = P2pReconnectPolicy.retryDelayMs(reconnectAttempt);
                        LimeLog.warning("Transient startup stage failure (" + stage + ", " + errorCode +
                                "); scheduling reconnect attempt " + (reconnectAttempt + 1) +
                                " in " + delayMs + " ms");
                        Toast.makeText(Game.this, R.string.p2p_reconnecting, Toast.LENGTH_SHORT).show();
                        pendingReconnectQuit = television || conn == null ? null : conn.captureReconnectQuit();
                        stopConnection(() -> reconnectHandler.postDelayed(
                                () -> prepareReplacementStream(reconnectAttempt + 1), delayMs));
                        return;
                    }

                    // If video initialization failed and the surface is still valid, display extra information for the user
                    if (stage.contains("video") && streamView.getHolder().getSurface().isValid()) {
                        Toast.makeText(Game.this, getResources().getText(R.string.video_decoder_init_failed), Toast.LENGTH_LONG).show();
                    }

                    String dialogText = getString(R.string.conn_error_msg) + " " + stage;
                    if (errorCode != 0) dialogText += " (" + getString(R.string.error_code_prefix) + " " + errorCode + ")";
                    if (detail != null) dialogText += "\n\n" + detail;

                    if (portFlags != 0) {
                        dialogText += "\n\n" + getResources().getString(R.string.check_ports_msg) + "\n" +
                                MoonBridge.stringifyPortFlags(portFlags, "\n");
                    }

                    if (portTestResult != MoonBridge.ML_TEST_RESULT_INCONCLUSIVE && portTestResult != 0)  {
                        dialogText += "\n\n" + getResources().getString(R.string.nettest_text_blocked);
                    }

                    if (actionLabelRes != 0 && onAction != null) {
                        Dialog.displayDialogWithAction(Game.this, R.string.conn_error_title, dialogText,
                                actionLabelRes, onAction, true);
                    } else {
                        Dialog.displayDialog(Game.this, R.string.conn_error_title, dialogText, true);
                    }
                }
            }
        });
    }

    @Override
    public void connectionTerminated(final int errorCode) {
        if (errorCode != 0) DiagnosticReport.connection(this, "ended", DiagnosticReport.streamReason(errorCode), errorCode);
        runOnUiThread(this::stopRemoteMicrophone);
        autoBitrateHandler.removeCallbacks(autoBitrateStableSample);
        autoBitrateHandler.removeCallbacks(contentAdaptiveControlRetry);

        // Perform a connection test if the failure could be due to a blocked port
        // This does network I/O, so don't do it on the main thread.
        final int portFlags = MoonBridge.getPortFlagsFromTerminationErrorCode(errorCode);
        final boolean privatePeerPath = NetHelper.isActiveNetworkVpn(this) ||
                NetHelper.isPrivateHostAddress(getIntent().getStringExtra(EXTRA_HOST));
        // Public port tests don't diagnose an encrypted tailnet path and can delay recovery.
        final int portTestResult = privatePeerPath
                ? MoonBridge.ML_TEST_RESULT_INCONCLUSIVE
                : MoonBridge.testClientConnectivity(ServerHelper.CONNECTION_TEST_SERVER,443, portFlags);

        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                if (backgroundSession != null) stopBackgroundStreamService();
                // Let the display go to sleep now
                getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);

                // Stop processing controller input
                controllerHandler.stop();
                if (virtualKeyOverlay != null) {
                    virtualKeyOverlay.releaseAllInputs();
                }

                // Ungrab input
                setInputGrabState(false);

                if (!displayedFailureDialog) {
                    int reconnectAttempt = getIntent().getIntExtra(EXTRA_P2P_RECONNECT_ATTEMPT, 0);
                    boolean exiting = isFinishing() || leavingStream || streamPageStopped;
                    boolean automatic = P2pReconnectPolicy.shouldRetry(errorCode, privatePeerPath, reconnectAttempt, exiting);
                    if (television && (automatic || P2pReconnectPolicy.offerManualTvRetry(errorCode, privatePeerPath, reconnectAttempt, exiting))) {
                        displayedFailureDialog = true;
                        LimeLog.warning("TV stream interrupted: " + errorCode + ", automatic retry=" + automatic);
                        showTvReconnect(automatic, R.string.tv_network_timeout, reconnectAttempt);
                        return;
                    }
                    if (automatic) {
                        displayedFailureDialog = true;
                        long delayMs = P2pReconnectPolicy.retryDelayMs(reconnectAttempt);
                        LimeLog.warning("Transient stream termination " + errorCode +
                                "; scheduling reconnect attempt " + (reconnectAttempt + 1) +
                                " in " + delayMs + " ms");
                        Toast.makeText(Game.this, R.string.p2p_reconnecting, Toast.LENGTH_SHORT).show();
                        pendingReconnectQuit = television || conn == null ? null : conn.captureReconnectQuit();
                        stopConnection(() -> reconnectHandler.postDelayed(
                                () -> prepareReplacementStream(reconnectAttempt + 1), delayMs));
                        return;
                    }

                    if (inPictureInPicture()) {
                        if (errorCode != MoonBridge.ML_ERROR_GRACEFUL_TERMINATION) {
                            Toast.makeText(Game.this, R.string.conn_terminated_msg, Toast.LENGTH_LONG).show();
                        }
                        disconnectFromStreamMenu();
                        return;
                    }
                    displayedFailureDialog = true;
                    LimeLog.severe("Connection terminated: " + errorCode);
                    stopConnection();

                    // Display the error dialog if it was an unexpected termination.
                    // Otherwise, just finish the activity immediately.
                    if (errorCode != MoonBridge.ML_ERROR_GRACEFUL_TERMINATION) {
                        String message;

                        if (portTestResult != MoonBridge.ML_TEST_RESULT_INCONCLUSIVE && portTestResult != 0) {
                            // If we got a blocked result, that supersedes any other error message
                            message = getResources().getString(R.string.nettest_text_blocked);
                        }
                        else {
                            switch (errorCode) {
                                case MoonBridge.ML_ERROR_NO_VIDEO_TRAFFIC:
                                    message = getResources().getString(R.string.no_video_received_error);
                                    break;

                                case MoonBridge.ML_ERROR_NO_VIDEO_FRAME:
                                    message = getResources().getString(R.string.no_frame_received_error);
                                    break;

                                case MoonBridge.ML_ERROR_UNEXPECTED_EARLY_TERMINATION:
                                case MoonBridge.ML_ERROR_PROTECTED_CONTENT:
                                    message = getResources().getString(R.string.early_termination_error);
                                    break;

                                case MoonBridge.ML_ERROR_FRAME_CONVERSION:
                                    message = getResources().getString(R.string.frame_conversion_error);
                                    break;

                                default:
                                    String errorCodeString;
                                    // We'll assume large errors are hex values
                                    if (Math.abs(errorCode) > 1000) {
                                        errorCodeString = Integer.toHexString(errorCode);
                                    }
                                    else {
                                        errorCodeString = Integer.toString(errorCode);
                                    }
                                    message = getResources().getString(R.string.conn_terminated_msg) + "\n\n" +
                                            getResources().getString(R.string.error_code_prefix) + " " + errorCodeString;
                                    break;
                            }
                        }

                        if (portFlags != 0) {
                            message += "\n\n" + getResources().getString(R.string.check_ports_msg) + "\n" +
                                    MoonBridge.stringifyPortFlags(portFlags, "\n");
                        }

                        Dialog.displayDialog(Game.this, R.string.conn_terminated_title,
                                message, true);
                    }
                    else {
                        finish();
                    }
                }
            }
        });
    }

    @Override
    public void connectionStatusUpdate(final int connectionStatus) {
        runOnUiThread(() -> {
            lastConnectionStatus = connectionStatus;
            updateConnectionWarning();
        });
    }

    private void updateConnectionWarning() {
        if (notificationOverlayView == null) return;
        if (prefConfig.disableWarnings || lastConnectionStatus == MoonBridge.CONN_STATUS_OKAY) {
            requestedNotificationOverlayVisibility = View.GONE;
        } else if (lastConnectionStatus == MoonBridge.CONN_STATUS_POOR) {
            if (autoBitrateSession != null && conn != null && conn.getAppliedLiveBitrate() > 0) {
                notificationOverlayView.setText(R.string.auto_bitrate_poor_network);
            } else {
                notificationOverlayView.setText(prefConfig.bitrate > 5000
                        ? R.string.slow_connection_msg : R.string.poor_connection_msg);
            }
            requestedNotificationOverlayVisibility = View.VISIBLE;
        }
        if (!isHidingOverlays) notificationOverlayView.setVisibility(requestedNotificationOverlayVisibility);
    }

    @Override
    public void connectionStarted() {
        String peer = com.limelight.piulink.access.DeviceAccessFlow.pinnedKey(this, getIntent().getStringExtra(EXTRA_PC_UUID));
        String label = (pcName == null ? "PiuLink" : pcName) + (peer == null ? "" : " · " + peer.substring(0, Math.min(12, peer.length())));
        String method = com.limelight.piulink.access.DeviceAccessFlow.sessionMethod(getIntent().getStringExtra(EXTRA_PC_UUID));
        int methodLabel = "trusted".equals(method) ? R.string.device_trusted_session : "once".equals(method) ?
                R.string.device_once_session : "password".equals(method) ? R.string.device_password_session : 0;
        String connection = methodLabel == 0 ? label : label + " · " + getString(methodLabel);
        LimeLog.info("PiuLink stream connected in " +
                (connectionStartedAt == 0 ? 0 : SystemClock.elapsedRealtime() - connectionStartedAt) + " ms");
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                // A late handshake must not resurrect a stream after Home/lock/exit.
                if (virtualKeyOverlay != null) {
                    virtualKeyOverlay.releaseAllInputs();
                }
                if (streamPageStopped || isFinishing() || isDestroyed()) {
                    if (connecting && conn != null) {
                        stopConnection(null, !television);
                    }
                    return;
                }
                connected = true; syncKeyboardOwner();
                syncGyroMouseState();
                attachStreamDisplayControls();
                final int syncGeneration = displaySwitchGeneration;
                MonitorSelection.syncSavedSessionDisplay(Game.this,
                        getIntent().getStringExtra(EXTRA_PC_UUID),
                        getIntent().getStringExtra(EXTRA_HOST),
                        getIntent().getBooleanExtra(EXTRA_SUPER_SCREEN, false),
                        getIntent().getStringExtra(EXTRA_DISPLAY_PREPARATION),
                        (w, h) -> {
                            if (syncGeneration != displaySwitchGeneration || streamPageStopped ||
                                    !connected || leavingStream || isFinishing() || isDestroyed()) return;
                            onVideoSizeRendered(w, h);
                        });
                if (com.limelight.piulink.PiuLinkRustBridge.nativeGetNdkDecodedFrames() > 0) {
                    firstVideoFrameRendered = true;
                    if (spinner != null) {
                        spinner.dismiss();
                        spinner = null;
                    }
                    showFirstTimeStreamOnboarding();
                }
                if (spinner != null && !firstVideoFrameRendered)
                    spinner.setMessage(getString(R.string.connection_waiting_first_frame));
                com.limelight.utils.ReminderNotifications.show(Game.this, R.string.reminder_stream_connected,
                        getText(R.string.reminder_stream_connected),
                        connection + "\n" + getString(R.string.device_connection_warning), false);

                if (television) TvLastSession.connected(Game.this, getIntent());
                else com.limelight.piulink.StreamEntryGuideOverlay.showIfFirstTime(
                        Game.this, prefConfig != null && prefConfig.touchscreenTrackpad);
                hostMicrophoneSupported = null;
                microphoneStatusChecked = false;
                updateInputHints();
                updateMicControls();
                streamConnectedAtMs = SystemClock.elapsedRealtime();
                videoReceiveWindow.reset();
                videoStallReported = false;
                connecting = false;
                contentAdaptiveAttempts = 0;
                contentAdaptiveControlTimedOut = false;
                autoBitrateHandler.removeCallbacks(contentAdaptiveControlRetry);
                autoBitrateHandler.post(contentAdaptiveControlRetry);
                if (hostScreenOffEnabled && conn != null && conn.supportsPiuLinkControl()) {
                    conn.setHostScreenOff(true);
                }
                if (lockOnDisconnectEnabled && conn != null && conn.supportsPiuLinkControl()) {
                    conn.setLockOnDisconnect(true);
                }
                updatePipAutoEnter();
                maybeRequestNotificationPermissionInForeground();
                // A recovered stream that remains stable earns one future roaming retry.
                reconnectHandler.postDelayed(() -> getIntent().putExtra(
                        EXTRA_P2P_RECONNECT_ATTEMPT, 0), P2P_RECONNECT_RESET_MS);

                autoBitrateHandler.removeCallbacks(autoBitrateStableSample);
                autoBitrateHandler.postDelayed(
                        autoBitrateStableSample,
                        5_000);

                // Hide the mouse cursor now after a short delay.
                // Doing it before dismissing the spinner seems to be undone
                // when the spinner gets displayed. On Android Q, even now
                // is too early to capture. We will delay a second to allow
                // the spinner to dismiss before capturing.
                Handler h = new Handler();
                h.postDelayed(new Runnable() {
                    @Override
                    public void run() {
                        if (!connected || streamPageStopped || isFinishing() || isDestroyed()) return;
                        setInputGrabState(true);
                        updateLocalCursor(prefConfig.localCursor);
                        // The Host has already selected the stable Sunshine device ID before
                        // this connection. Replaying a numeric F-key shortcut here can target a
                        // different display after Sunshine restarts and reorders its inventory.
                    }
                }, 500);

                // Keep the display on
                getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);

                // Update GameManager state to indicate we're in game
                UiHelper.notifyStreamConnected(Game.this);

                hideSystemUi(1000);
            }
        });

        // Report this shortcut being used (off the main thread to prevent ANRs)
        ComputerDetails computer = new ComputerDetails();
        computer.name = pcName;
        computer.uuid = Game.this.getIntent().getStringExtra(EXTRA_PC_UUID);
        ShortcutHelper shortcutHelper = new ShortcutHelper(this);
        shortcutHelper.reportComputerShortcutUsed(computer);
        if (appName != null) {
            // This may be null if launched from the "Resume Session" PC context menu item
            shortcutHelper.reportGameLaunched(computer, app);
        }
    }

    @Override
    public void displayMessage(final String message) {
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                Toast.makeText(Game.this, message, Toast.LENGTH_LONG).show();
            }
        });
    }

    @Override
    public void displayTransientMessage(final String message) {
        if (!prefConfig.disableWarnings) {
            runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    Toast.makeText(Game.this, message, Toast.LENGTH_LONG).show();
                }
            });
        }
    }

    @Override
    public void rumble(short controllerNumber, short lowFreqMotor, short highFreqMotor) {
        LimeLog.info(String.format((Locale)null, "Rumble on gamepad %d: %04x %04x", controllerNumber, lowFreqMotor, highFreqMotor));

        controllerHandler.handleRumble(controllerNumber, lowFreqMotor, highFreqMotor);
    }

    @Override
    public void rumbleTriggers(short controllerNumber, short leftTrigger, short rightTrigger) {
        LimeLog.info(String.format((Locale)null, "Rumble on gamepad triggers %d: %04x %04x", controllerNumber, leftTrigger, rightTrigger));

        controllerHandler.handleRumbleTriggers(controllerNumber, leftTrigger, rightTrigger);
    }

    @Override
    public void setHdrMode(boolean enabled, byte[] hdrMetadata) {
        DiagnosticReport.playbackEvent("stream.android.hdr_mode",
                "Display HDR mode: " + (enabled ? "enabled" : "disabled"), enabled ? 1 : 0);
        decoderRenderer.setHdrMode(enabled, hdrMetadata);
    }

    @Override
    public void setMotionEventState(short controllerNumber, byte motionType, short reportRateHz) {
        controllerHandler.handleSetMotionEventState(controllerNumber, motionType, reportRateHz);
    }

    @Override
    public void setControllerLED(short controllerNumber, byte r, byte g, byte b) {
        controllerHandler.handleSetControllerLED(controllerNumber, r, g, b);
    }

    // Surface callbacks run on the main thread. A late callback from an older
    // Activity cannot tear down the replacement Activity's decoder.
    private static Object currentSurfaceOwner;
    private final Object surfaceOwner = new Object();

    private void detachOwnedSurface() {
        if (currentSurfaceOwner != surfaceOwner) return;
        currentSurfaceOwner = null;
        com.limelight.piulink.PiuLinkRustBridge.nativeDetachStreamSurface();
    }

    @Override
    public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
        if (leavingStream || isFinishing() || isDestroyed()) return;
        if (!surfaceCreated) {
            throw new IllegalStateException("Surface changed before creation!");
        }

        activeInstance = this;
        if (!attemptedConnection) {
            attemptedConnection = true;

            // Update GameManager state to indicate we're "loading" while connecting
            UiHelper.notifyStreamConnecting(Game.this);

            com.limelight.piulink.PiuLinkRustBridge.setNdkFirstFrameListener(this::onFirstVideoFrameRendered);
            currentSurfaceOwner = surfaceOwner;
            com.limelight.piulink.PiuLinkRustBridge.nativeAttachStreamSurface(holder.getSurface(), true);
            decoderRenderer.setRenderTarget(holder);
            connecting = true;
            conn.start(new AndroidAudioRenderer(Game.this, prefConfig.enableAudioFx),
                    decoderRenderer, Game.this);
        } else if (connected || connecting) {
            com.limelight.piulink.PiuLinkRustBridge.setNdkFirstFrameListener(this::onFirstVideoFrameRendered);
            currentSurfaceOwner = surfaceOwner;
            boolean ndk = com.limelight.piulink.PiuLinkRustBridge.nativeIsNdkVideoActive();
            boolean attached = com.limelight.piulink.PiuLinkRustBridge.nativeAttachStreamSurface(
                    holder.getSurface(), false);
            if (ndk && !attached) {
                LimeLog.warning("NDK surface restore failed; requesting stream recovery");
                connectionTerminated(-101);
                return;
            }
            decoderRenderer.setRenderTarget(holder);
            if (streamView != null) {
                streamView.post(this::updateSoftwareKeyboardState);
            }
        }
    }

    @Override
    public void surfaceCreated(SurfaceHolder holder) {
        float desiredFrameRate;

        surfaceCreated = true;
        DiagnosticReport.playbackEvent("stream.android.surface_state", "Video surface created", 1);

        // Android will pick the lowest matching refresh rate for a given frame rate value, so we want
        // to report the true FPS value if refresh rate reduction is enabled. We also report the true
        // FPS value if there's no suitable matching refresh rate. In that case, Android could try to
        // select a lower refresh rate that avoids uneven pull-down (ex: 30 Hz for a 60 FPS stream on
        // a display that maxes out at 50 Hz).
        if (mayReduceRefreshRate() || desiredRefreshRate < prefConfig.fps) {
            desiredFrameRate = prefConfig.fps;
        }
        else {
            // Otherwise, we will pretend that our frame rate matches the refresh rate we picked in
            // prepareDisplayForRendering(). This will usually be the highest refresh rate that our
            // frame rate evenly divides into, which ensures the lowest possible display latency.
            desiredFrameRate = desiredRefreshRate;
        }

        // Tell the OS about our frame rate to allow it to adapt the display refresh rate appropriately
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            // We want to change frame rate even if it's not seamless, since prepareDisplayForRendering()
            // will not set the display mode on S+ if it only differs by the refresh rate. It depends
            // on us to trigger the frame rate switch here.
            holder.getSurface().setFrameRate(desiredFrameRate,
                    Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE,
                    Surface.CHANGE_FRAME_RATE_ALWAYS);
        }
        else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            holder.getSurface().setFrameRate(desiredFrameRate,
                    Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE);
        }
    }

    @Override
    public void surfaceDestroyed(SurfaceHolder holder) {
        if (!surfaceCreated) {
            throw new IllegalStateException("Surface destroyed before creation!");
        }
        DiagnosticReport.playbackEvent("stream.android.surface_state", "Video surface destroyed", 0);

        surfaceCreated = false;

        if (attemptedConnection) {
            boolean keepAliveForPicker = suppressDisconnectOnTransientActivity && (connected || connecting);
            if ((backgroundSession != null || keepAliveForPicker) && !leavingStream && !isFinishing() && !pipExited) {
                // BackgroundStreamService or the system document picker keeps the
                // session alive across Activity stop; detach the destroyed surface
                // without tearing down NvConnection.
                detachOwnedSurface();
                decoderRenderer.setRenderTarget(null);
                return;
            }
            // Let the decoder know immediately that the surface is gone
            detachOwnedSurface();
            decoderRenderer.prepareForStop();

            if (connecting || connected) {
                stopConnection(null, !television && (isFinishing() || leavingStream || inPictureInPicture() || (pipExited && backgroundSession != null)));
            }
            attemptedConnection = false;
        }
    }

    @Override
    public void mouseMove(int deltaX, int deltaY) {
        if (conn == null) {
            return;
        }
        conn.sendMouseMove((short) deltaX, (short) deltaY);
    }

    @Override
    public void mouseButtonEvent(int buttonId, boolean down) {
        byte buttonIndex;

        switch (buttonId)
        {
        case EvdevListener.BUTTON_LEFT:
            buttonIndex = MouseButtonPacket.BUTTON_LEFT;
            break;
        case EvdevListener.BUTTON_MIDDLE:
            buttonIndex = MouseButtonPacket.BUTTON_MIDDLE;
            break;
        case EvdevListener.BUTTON_RIGHT:
            buttonIndex = MouseButtonPacket.BUTTON_RIGHT;
            break;
        case EvdevListener.BUTTON_X1:
            buttonIndex = MouseButtonPacket.BUTTON_X1;
            break;
        case EvdevListener.BUTTON_X2:
            buttonIndex = MouseButtonPacket.BUTTON_X2;
            break;
        default:
            LimeLog.warning("Unhandled button: "+buttonId);
            return;
        }

        if (conn == null) {
            return;
        }
        if (down) {
            conn.sendMouseButtonDown(buttonIndex);
        }
        else {
            conn.sendMouseButtonUp(buttonIndex);
        }
    }

    @Override
    public void mouseVScroll(byte amount) {
        if (conn == null) {
            return;
        }
        conn.sendMouseScroll(amount);
    }

    @Override
    public void mouseHScroll(byte amount) {
        if (conn == null) {
            return;
        }
        conn.sendMouseHScroll(amount);
    }

    @Override
    public void keyboardEvent(boolean buttonDown, short keyCode) {
        int target = keySettings.target(keyCode);
        short keyMap = keyboardTranslator.translate(target, -1);
        if (keyMap != 0) {
            // handleSpecialKeys() takes the Android keycode
            if (handleSpecialKeys(keyCode, buttonDown)) {
                return;
            }

            sendOwnedKey(-1, keyCode, target, keyMap, buttonDown, (byte)0, null);
        }
    }

    @Override
    public void onSystemUiVisibilityChange(int visibility) {
        // Don't do anything if we're not connected
        if (!connected) {
            return;
        }

        // This flag is set for all devices
        if ((visibility & View.SYSTEM_UI_FLAG_FULLSCREEN) == 0) {
            hideSystemUi(2000);
        }
        else if ((visibility & View.SYSTEM_UI_FLAG_HIDE_NAVIGATION) == 0) {
            hideSystemUi(2000);
        }
    }

    PerformanceOverlayData lastJavaHud;

    @Override
    public void onPerfUpdate(final PerformanceOverlayData data) {
        if (com.limelight.piulink.PiuLinkRustBridge.nativeIsNdkVideoActive()) {
            return;
        }
        runOnUiThread(() -> renderJavaHud(data));
    }

    void renderJavaHud(PerformanceOverlayData data) {
        if (isFinishing() || isDestroyed() || performanceOverlayView == null || hudMode == HUD_MODE_OFF
                || com.limelight.piulink.PiuLinkRustBridge.nativeIsNdkVideoActive()) return;
        lastJavaHud = data;
        List<PerformanceOverlayData.Row> rows = new ArrayList<>(data.rows);
        List<String> footers = new ArrayList<>();
        if (hudMode == HUD_MODE_SIMPLE && rows.size() > 2) {
            rows.subList(2, rows.size()).clear();
        }
        if (hudMode == HUD_MODE_DETAILED) {
            rows.addAll(buildEnginePerformanceRows());
            if (!inviteRouteStatus.isEmpty()) footers.add(inviteRouteStatus);
            String mouseStats = mouseInputStats.takeSummary(android.os.SystemClock.uptimeMillis());
            String touchStats = touchInputStats.takeSummary(android.os.SystemClock.uptimeMillis())
                    .replace("Mouse input:", "Touch input:");
            if (!mouseStats.isEmpty()) footers.add(mouseStats);
            if (!touchStats.isEmpty()) footers.add(touchStats);
        }
        performanceOverlayView.setRows(rows, footers);
        if (hudMode != HUD_MODE_OFF && !isHidingOverlays && !streamMenuOpen) {
            performanceOverlayView.setVisibility(View.VISIBLE);
            updatePerformanceOverlayGeometry();
        }
    }

    @Override
    public void onVideoThroughputSample(int receivedKbps, int lost, int frames, int rttMs, long sampledAtMs) {
        runOnUiThread(() -> {
            if (autoBitrateSession != null && connected && !streamPageStopped) {
                autoBitrateSession.recordThroughputSample(receivedKbps, sampledAtMs);
                applyBitrateFeedback(receivedKbps, lost, frames, rttMs, sampledAtMs);
            }
        });
    }

    private void applyBitrateFeedback(int receivedKbps, int lost, int frames, int rttMs, long sampledAtMs) {
        if (conn == null || !conn.supportsPiuLinkControl() || backgroundBitrate.isActive() ||
                streamBitrateChangePending || manualStreamBitrateKbps > 0) return;
        int applied = conn.getAppliedLiveBitrate();
        int target = autoBitrateSession.nextEncoderTarget(applied, receivedKbps, lost, frames, rttMs, sampledAtMs);
        if (target > 0 && conn.setLiveBitrate(target)) {
            lastRequestedNetworkBitrate = target;
            LimeLog.info("Adaptive bitrate request " + applied + " -> " + target +
                    " Kbps, lost " + lost + "/" + frames + " frames, RTT " + rttMs + " ms");
        }
    }

    private List<PerformanceOverlayData.Row> buildEnginePerformanceRows() {
        List<PerformanceOverlayData.Row> rows = new ArrayList<>();
        NvConnection connection = conn;
        int ceilingKbps = autoBitrateSession != null
                ? autoBitrateSession.getSelectedKbps() : prefConfig.bitrate;
        String rateLabel = getString(R.string.perf_row_rate);
        if (connection == null || !connection.supportsPiuLinkControl()) {
            rows.add(new PerformanceOverlayData.Row(
                    rateLabel,
                    getString(R.string.perf_rate_unsupported_value, ceilingKbps / 1000f),
                    getString(R.string.perf_rate_unsupported_detail)));
            return rows;
        }

        int appliedKbps = connection.getAppliedLiveBitrate();
        String historyMbps = autoBitrateSession != null &&
                autoBitrateSession.hasHistoricalVideoThroughput()
                ? String.format(Locale.US, "%.2f Mbps",
                        autoBitrateSession.getHistoricalVideoKbps() / 1000f)
                : getString(R.string.perf_compact_collecting);
        int adaptiveState = connection.getContentAdaptiveState();
        String adaptive = adaptiveState == 2
                ? getString(R.string.perf_compact_adaptive_on)
                : adaptiveState == 1
                ? getString(R.string.perf_compact_adaptive_off)
                : adaptiveState == 0
                ? getString(R.string.perf_compact_adaptive_rejected)
                : contentAdaptiveControlTimedOut
                ? getString(R.string.perf_compact_adaptive_timeout)
                : getString(R.string.perf_compact_adaptive_pending);
        String hostTarget = appliedKbps > 0
                ? String.format(Locale.US, "%.1f Mbps", appliedKbps / 1000f)
                : getString(R.string.perf_compact_collecting);
        String networkMode = getString(autoBitrateSession == null || manualStreamBitrateKbps > 0 ? R.string.perf_rate_manual :
                appliedKbps > 0 ? R.string.perf_rate_auto : R.string.perf_rate_startup_only);
        rows.add(new PerformanceOverlayData.Row(
                rateLabel,
                getString(R.string.perf_rate_value, historyMbps),
                getString(R.string.perf_rate_detail, ceilingKbps / 1000f, hostTarget)));
        rows.add(new PerformanceOverlayData.Row(
                getString(R.string.perf_row_mode),
                networkMode,
                getString(R.string.perf_mode_detail, adaptive)));
        return rows;
    }

    @Override
    public void onUsbPermissionPromptStarting() {
        // Disable PiP auto-enter while the USB permission prompt is on-screen. This prevents
        // us from entering PiP while the user is interacting with the OS permission dialog.
        suppressPipRefCount++;
        updatePipAutoEnter();
    }

    @Override
    public void onUsbPermissionPromptCompleted() {
        suppressPipRefCount--;
        updatePipAutoEnter();
    }

    @Override
    public boolean onKey(View view, int keyCode, KeyEvent keyEvent) {
        if (view == streamView && handleStreamOverlayNavigation(keyCode, keyEvent)) {
            return true;
        }
        switch (keyEvent.getAction()) {
            case KeyEvent.ACTION_DOWN:
                return handleKeyDown(keyEvent);
            case KeyEvent.ACTION_UP:
                return handleKeyUp(keyEvent);
            case KeyEvent.ACTION_MULTIPLE:
                return handleKeyMultiple(keyEvent);
            default:
                return false;
        }
    }
}
