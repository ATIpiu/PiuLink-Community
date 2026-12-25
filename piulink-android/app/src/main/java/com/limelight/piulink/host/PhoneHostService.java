package com.limelight.piulink.host;

import android.app.Activity;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.ServiceInfo;
import android.hardware.display.DisplayManager;
import android.media.projection.MediaProjection;
import android.media.projection.MediaProjectionManager;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.text.TextUtils;
import android.util.DisplayMetrics;
import android.view.Display;
import android.view.WindowManager;

import androidx.core.content.ContextCompat;

import com.limelight.LimeLog;
import com.limelight.PcView;
import com.limelight.R;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.util.Iterator;
import java.util.concurrent.CopyOnWriteArraySet;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicLong;

/**
 * Foreground service hosting the PiuLink Android phone-host runtime:
 * native host engine lifecycle, MediaProjection capture, mDNS, clipboard,
 * event polling, and PIN/status notifications.
 */
public final class PhoneHostService extends Service {
    public static final String ACTION_START = "labs.atipiu.piulink.host.ACTION_START";
    public static final String ACTION_STOP = "labs.atipiu.piulink.host.ACTION_STOP";
    public static final String ACTION_ATTACH_PROJECTION = "labs.atipiu.piulink.host.ACTION_ATTACH_PROJECTION";

    public static final String EXTRA_DEVICE_NAME = "device_name";
    public static final String EXTRA_BASE_PORT = "base_port";
    public static final String EXTRA_RESULT_CODE = "result_code";
    public static final String EXTRA_RESULT_DATA = "result_data";

    public static final String PREFS_NAME = "piulink_phone_host";
    public static final String PREF_DEVICE_NAME = "device_name";
    public static final String PREF_BASE_PORT = "base_port";
    public static final int DEFAULT_BASE_PORT = 48989;

    private static final String CHANNEL_SERVICE = "piulink_phone_host_service";
    private static final String CHANNEL_PIN = "piulink_phone_host_pin";
    private static final int NOTIFICATION_ID = 48020;
    private static final int PIN_NOTIFICATION_ID = 48021;

    private static final long EVENT_POLL_INTERVAL_MS = 16L;
    private static final long STATUS_POLL_INTERVAL_MS = 1000L;
    private static final int DEFAULT_BITRATE_BPS = 8_000_000;
    private static final int DEFAULT_FPS = 60;

    public interface StatusListener {
        void onHostStateChanged(HostSnapshot snapshot);
        default void onPinRequested(String clientInfo) { }
        default void onProjectionRequired() { }
    }

    public static final class HostSnapshot {
        public final boolean running;
        public final boolean streaming;
        public final boolean hasProjection;
        public final boolean projectionRequired;
        public final boolean pinRequested;
        public final String pinClientInfo;
        public final String deviceName;
        public final int basePort;
        public final String fingerprint;
        public final String inviteCode;
        public final boolean inviteActive;
        public final int screenWidth;
        public final int screenHeight;
        public final int refreshHz;
        public final long videoFrames;
        public final long audioFrames;
        public final long inputEvents;
        public final String lastError;

        HostSnapshot(boolean running, boolean streaming, boolean hasProjection,
                     boolean projectionRequired, boolean pinRequested, String pinClientInfo,
                     String deviceName, int basePort, String fingerprint,
                     String inviteCode, boolean inviteActive,
                     int screenWidth, int screenHeight, int refreshHz,
                     long videoFrames, long audioFrames, long inputEvents, String lastError) {
            this.running = running;
            this.streaming = streaming;
            this.hasProjection = hasProjection;
            this.projectionRequired = projectionRequired;
            this.pinRequested = pinRequested;
            this.pinClientInfo = pinClientInfo;
            this.deviceName = deviceName;
            this.basePort = basePort;
            this.fingerprint = fingerprint;
            this.inviteCode = inviteCode;
            this.inviteActive = inviteActive;
            this.screenWidth = screenWidth;
            this.screenHeight = screenHeight;
            this.refreshHz = refreshHz;
            this.videoFrames = videoFrames;
            this.audioFrames = audioFrames;
            this.inputEvents = inputEvents;
            this.lastError = lastError;
        }

        public static HostSnapshot idle(String deviceName, int basePort) {
            return new HostSnapshot(
                    false, false, false, false, false, "",
                    deviceName, basePort, "", "", false,
                    0, 0, 0, 0L, 0L, 0L, ""
            );
        }
    }

    private static final class CaptureConfig {
        final int width;
        final int height;
        final int fps;
        final int bitrateBps;
        final String codec;

        CaptureConfig(int width, int height, int fps, int bitrateBps, String codec) {
            this.width = width;
            this.height = height;
            this.fps = fps;
            this.bitrateBps = bitrateBps;
            this.codec = codec;
        }
    }

    private static final CopyOnWriteArraySet<StatusListener> LISTENERS = new CopyOnWriteArraySet<>();
    private static final Handler MAIN_HANDLER = new Handler(Looper.getMainLooper());
    private static volatile PhoneHostService activeInstance;
    private static volatile HostSnapshot latestSnapshot = HostSnapshot.idle(defaultDeviceName(), DEFAULT_BASE_PORT);

    private final AtomicBoolean pollActive = new AtomicBoolean(false);
    private final AtomicLong localVideoFrames = new AtomicLong(0L);
    private final AtomicLong localAudioFrames = new AtomicLong(0L);
    private final AtomicLong localInputEvents = new AtomicLong(0L);
    private final Object captureLock = new Object();

    private Thread pollThread;
    private volatile boolean hostCoreRunning;
    private volatile boolean capturing;
    private volatile boolean projectionRequired;
    private volatile boolean pinRequested;
    private volatile String pinClientInfo = "";
    private volatile String currentDeviceName = defaultDeviceName();
    private volatile int currentBasePort = DEFAULT_BASE_PORT;
    private volatile String lastError = "";
    private volatile int screenWidth;
    private volatile int screenHeight;
    private volatile int lastObservedScreenWidth;
    private volatile int lastObservedScreenHeight;
    private volatile int screenDpi = 320;
    private volatile int screenRefreshHz = 60;
    private volatile boolean displayListenerRegistered;

    private volatile ExecutorService reconfigureExecutor;

    private static ExecutorService createReconfigureExecutor() {
        return Executors.newSingleThreadExecutor(r -> {
            Thread t = new Thread(r, "PiuLink-PhoneHost-Reconfig");
            t.setDaemon(true);
            return t;
        });
    }

    private final DisplayManager.DisplayListener displayListener = new DisplayManager.DisplayListener() {
        @Override
        public void onDisplayAdded(int displayId) { }

        @Override
        public void onDisplayRemoved(int displayId) { }

        @Override
        public void onDisplayChanged(int displayId) {
            if (displayId != Display.DEFAULT_DISPLAY || !hostCoreRunning) {
                return;
            }
            refreshDisplayMetrics();
            final int nextW = screenWidth;
            final int nextH = screenHeight;
            final int nextHz = screenRefreshHz;
            if (nextW == lastObservedScreenWidth && nextH == lastObservedScreenHeight) {
                return;
            }
            lastObservedScreenWidth = nextW;
            lastObservedScreenHeight = nextH;

            ExecutorService exec = reconfigureExecutor;
            if (exec == null || exec.isShutdown()) {
                return;
            }
            try {
                exec.execute(() -> {
                    synchronized (captureLock) {
                        AndroidScreenEncoder enc = screenEncoder;
                        PiuLinkHostInputService inputService = PiuLinkHostInputService.getInstance();
                        if (capturing && enc != null) {
                            // Keep the active session's negotiated canvas intact so client hardware decoders
                            // never clip mid-stream SPS dimension swaps; VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR
                            // automatically scales and centers the rotated display inside the live canvas,
                            // while PiuLinkHostInputService un-letterboxes touch/mouse coordinates accurately.
                            if (inputService != null) {
                                inputService.updateDisplayGeometry(
                                        nextW, nextH, enc.getEncodedWidth(), enc.getEncodedHeight());
                            }
                            enc.requestKeyFrame();
                        } else {
                            if (inputService != null) {
                                inputService.updateDisplayGeometry(nextW, nextH, nextW, nextH);
                            }
                            if (HostNativeBridge.isLoaded()) {
                                HostNativeBridge.updateScreen(nextW, nextH, nextHz);
                            }
                        }
                    }
                    refreshAndBroadcastStatus();
                });
            } catch (RejectedExecutionException ignored) { }
        }
    };

    private volatile MediaProjection mediaProjection;
    private volatile AndroidScreenEncoder screenEncoder;
    private volatile AndroidAudioCapturer audioCapturer;
    private volatile CaptureConfig pendingCaptureConfig;
    private HostMdnsAdvertiser mdnsAdvertiser;
    private HostClipboardBridge clipboardBridge;

    private final MediaProjection.Callback projectionCallback = new MediaProjection.Callback() {
        @Override
        public void onStop() {
            LimeLog.info("PhoneHostService: MediaProjection stopped by system/user");
            stopCaptureInternal();
            mediaProjection = null;
            if (hostCoreRunning) {
                promoteForeground(false);
                refreshAndBroadcastStatus();
            }
        }
    };

    private final Runnable periodicStatusTask = new Runnable() {
        @Override
        public void run() {
            if (!hostCoreRunning) {
                return;
            }
            refreshAndBroadcastStatus();
            MAIN_HANDLER.postDelayed(this, STATUS_POLL_INTERVAL_MS);
        }
    };

    public static String defaultDeviceName() {
        String model = Build.MODEL;
        if (TextUtils.isEmpty(model)) {
            return "Android Phone";
        }
        return model.trim();
    }

    public static String getSavedDeviceName(Context context) {
        SharedPreferences prefs = context.getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
        String saved = prefs.getString(PREF_DEVICE_NAME, null);
        return TextUtils.isEmpty(saved) ? defaultDeviceName() : saved.trim();
    }

    public static int getSavedBasePort(Context context) {
        SharedPreferences prefs = context.getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
        int port = prefs.getInt(PREF_BASE_PORT, DEFAULT_BASE_PORT);
        if (port == 47989) {
            return DEFAULT_BASE_PORT;
        }
        return isValidPort(port) ? port : DEFAULT_BASE_PORT;
    }

    public static void saveConfig(Context context, String deviceName, int basePort) {
        String cleanName = TextUtils.isEmpty(deviceName) ? defaultDeviceName() : deviceName.trim();
        int cleanPort = isValidPort(basePort) ? basePort : DEFAULT_BASE_PORT;
        context.getSharedPreferences(PREFS_NAME, MODE_PRIVATE)
                .edit()
                .putString(PREF_DEVICE_NAME, cleanName)
                .putInt(PREF_BASE_PORT, cleanPort)
                .apply();
    }

    public static boolean isValidPort(int port) {
        return port >= 1024 && port <= 65535;
    }

    public static void addStatusListener(StatusListener listener) {
        if (listener == null) {
            return;
        }
        LISTENERS.add(listener);
        HostSnapshot snap = latestSnapshot;
        MAIN_HANDLER.post(() -> listener.onHostStateChanged(snap));
    }

    public static void removeStatusListener(StatusListener listener) {
        if (listener != null) {
            LISTENERS.remove(listener);
        }
    }

    public static HostSnapshot getLatestSnapshot() {
        return latestSnapshot;
    }

    public static boolean isServiceRunning() {
        PhoneHostService inst = activeInstance;
        return inst != null && inst.hostCoreRunning;
    }

    public static boolean hasActiveProjection() {
        PhoneHostService inst = activeInstance;
        return inst != null && inst.mediaProjection != null;
    }

    public static void clearPinPrompt() {
        PhoneHostService inst = activeInstance;
        if (inst != null) {
            inst.pinRequested = false;
            inst.pinClientInfo = "";
            NotificationManager nm = (NotificationManager) inst.getSystemService(NOTIFICATION_SERVICE);
            if (nm != null) {
                nm.cancel(PIN_NOTIFICATION_ID);
            }
            inst.refreshAndBroadcastStatus();
        }
    }

    public static void startService(Context context, String deviceName, int basePort,
                                    int resultCode, Intent resultData) {
        Intent intent = new Intent(context, PhoneHostService.class);
        intent.setAction(ACTION_START);
        intent.putExtra(EXTRA_DEVICE_NAME, TextUtils.isEmpty(deviceName) ? getSavedDeviceName(context) : deviceName.trim());
        intent.putExtra(EXTRA_BASE_PORT, isValidPort(basePort) ? basePort : getSavedBasePort(context));
        if (resultCode == Activity.RESULT_OK && resultData != null) {
            intent.putExtra(EXTRA_RESULT_CODE, resultCode);
            intent.putExtra(EXTRA_RESULT_DATA, resultData);
        }
        ContextCompat.startForegroundService(context, intent);
    }

    public static void attachProjection(Context context, int resultCode, Intent resultData) {
        Intent intent = new Intent(context, PhoneHostService.class);
        intent.setAction(ACTION_ATTACH_PROJECTION);
        intent.putExtra(EXTRA_RESULT_CODE, resultCode);
        intent.putExtra(EXTRA_RESULT_DATA, resultData);
        ContextCompat.startForegroundService(context, intent);
    }

    public static void stopService(Context context) {
        Intent intent = new Intent(context, PhoneHostService.class);
        intent.setAction(ACTION_STOP);
        context.startService(intent);
    }

    @Override
    public void onCreate() {
        super.onCreate();
        activeInstance = this;
        currentDeviceName = getSavedDeviceName(this);
        currentBasePort = getSavedBasePort(this);
        ensureNotificationChannels();
        refreshDisplayMetrics();
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        String action = intent == null ? null : intent.getAction();
        if (ACTION_STOP.equals(action)) {
            stopHostEverything();
            stopSelf();
            return START_NOT_STICKY;
        }

        int resultCode = intent == null ? Activity.RESULT_CANCELED
                : intent.getIntExtra(EXTRA_RESULT_CODE, Activity.RESULT_CANCELED);
        Intent resultData = intent == null ? null : getResultDataExtra(intent);
        boolean incomingProjection = resultCode == Activity.RESULT_OK && resultData != null;

        if (ACTION_ATTACH_PROJECTION.equals(action)) {
            if (!hostCoreRunning) {
                currentDeviceName = getSavedDeviceName(this);
                currentBasePort = getSavedBasePort(this);
            }
            if (!promoteForeground(incomingProjection || mediaProjection != null)) {
                stopSelfResult(startId);
                return START_NOT_STICKY;
            }
            if (incomingProjection) {
                attachMediaProjectionInternal(resultCode, resultData);
            }
            if (!hostCoreRunning) {
                startHostCore();
            } else {
                refreshAndBroadcastStatus();
            }
            return START_STICKY;
        }

        // ACTION_START (or system restart)
        String reqName = intent == null ? null : intent.getStringExtra(EXTRA_DEVICE_NAME);
        int reqPort = intent == null ? getSavedBasePort(this)
                : intent.getIntExtra(EXTRA_BASE_PORT, getSavedBasePort(this));
        currentDeviceName = TextUtils.isEmpty(reqName) ? getSavedDeviceName(this) : reqName.trim();
        currentBasePort = isValidPort(reqPort) ? reqPort : getSavedBasePort(this);
        saveConfig(this, currentDeviceName, currentBasePort);

        if (!promoteForeground(incomingProjection || mediaProjection != null)) {
            stopSelfResult(startId);
            return START_NOT_STICKY;
        }

        if (incomingProjection) {
            attachMediaProjectionInternal(resultCode, resultData);
        }

        if (!hostCoreRunning) {
            startHostCore();
        } else {
            refreshAndBroadcastStatus();
        }
        return START_STICKY;
    }

    @Override
    public void onDestroy() {
        stopHostEverything();
        if (activeInstance == this) {
            activeInstance = null;
        }
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    private void ensureNotificationChannels() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            return;
        }
        NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        if (nm == null) {
            return;
        }
        NotificationChannel serviceChannel = new NotificationChannel(
                CHANNEL_SERVICE,
                "手机被控端保活服务",
                NotificationManager.IMPORTANCE_LOW
        );
        serviceChannel.setDescription("保持 PiuLink 手机被控端在后台运行并支持屏幕共享");
        nm.createNotificationChannel(serviceChannel);

        NotificationChannel pinChannel = new NotificationChannel(
                CHANNEL_PIN,
                "被控端配对请求提醒",
                NotificationManager.IMPORTANCE_HIGH
        );
        pinChannel.setDescription("当有远程客户端请求与本机配对时弹出提醒");
        nm.createNotificationChannel(pinChannel);
    }

    private boolean promoteForeground(boolean withMediaProjection) {
        Notification notification = buildServiceNotification(withMediaProjection);
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                int type = ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE;
                if (withMediaProjection) {
                    type |= ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION;
                }
                startForeground(NOTIFICATION_ID, notification, type);
            } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                if (withMediaProjection) {
                    startForeground(NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION);
                } else {
                    startForeground(NOTIFICATION_ID, notification);
                }
            } else {
                startForeground(NOTIFICATION_ID, notification);
            }
            return true;
        } catch (IllegalStateException | SecurityException e) {
            lastError = "无法启动前台服务: " + e.getMessage();
            LimeLog.warning("PhoneHostService: startForeground failed: " + e);
            return false;
        }
    }

    private Notification buildServiceNotification(boolean withMediaProjection) {
        Intent openIntent = new Intent(this, PcView.class)
                .addFlags(Intent.FLAG_ACTIVITY_REORDER_TO_FRONT | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        PendingIntent openPi = PendingIntent.getActivity(
                this, 10, openIntent,
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE
        );

        Intent stopIntent = new Intent(this, PhoneHostService.class).setAction(ACTION_STOP);
        PendingIntent stopPi = PendingIntent.getService(
                this, 11, stopIntent,
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE
        );

        String contentText;
        if (capturing) {
            contentText = "正在串流屏幕 · " + currentDeviceName + " (:" + currentBasePort + ")";
        } else if (withMediaProjection) {
            contentText = "等待连接 · 屏幕共享已就绪 (:" + currentBasePort + ")";
        } else {
            contentText = "等待连接 · 尚未授予屏幕共享权限 (:" + currentBasePort + ")";
        }

        Notification.Builder builder = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O
                ? new Notification.Builder(this, CHANNEL_SERVICE)
                : new Notification.Builder(this);

        builder.setSmallIcon(R.mipmap.ic_launcher)
                .setContentTitle("PiuLink 手机被控端运行中")
                .setContentText(contentText)
                .setOngoing(true)
                .setCategory(Notification.CATEGORY_SERVICE)
                .setContentIntent(openPi)
                .addAction(0, "停止被控端", stopPi);

        return builder.build();
    }

    private void updateForegroundNotification() {
        NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        if (nm != null && hostCoreRunning) {
            nm.notify(NOTIFICATION_ID, buildServiceNotification(mediaProjection != null));
        }
    }

    private void showPinNotification(String clientInfo) {
        NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        if (nm == null) {
            return;
        }
        Intent openIntent = new Intent(this, PcView.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_REORDER_TO_FRONT | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        PendingIntent openPi = PendingIntent.getActivity(
                this, 12, openIntent,
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE
        );

        Notification.Builder builder = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O
                ? new Notification.Builder(this, CHANNEL_PIN)
                : new Notification.Builder(this);

        String detail = TextUtils.isEmpty(clientInfo)
                ? "有设备请求配对，请打开 PiuLink 输入 4 位 PIN 码"
                : clientInfo + " 请求配对，请打开 PiuLink 输入 4 位 PIN 码";

        builder.setSmallIcon(R.mipmap.ic_launcher)
                .setContentTitle("PiuLink 配对授权请求")
                .setContentText(detail)
                .setAutoCancel(true)
                .setPriority(Notification.PRIORITY_HIGH)
                .setCategory(Notification.CATEGORY_RECOMMENDATION)
                .setContentIntent(openPi);

        nm.notify(PIN_NOTIFICATION_ID, builder.build());
    }

    private void refreshDisplayMetrics() {
        DisplayMetrics dm = new DisplayMetrics();
        WindowManager wm = (WindowManager) getSystemService(WINDOW_SERVICE);
        Display display = null;
        if (wm != null) {
            display = wm.getDefaultDisplay();
        }
        if (display == null) {
            DisplayManager displayManager = (DisplayManager) getSystemService(DISPLAY_SERVICE);
            if (displayManager != null) {
                display = displayManager.getDisplay(Display.DEFAULT_DISPLAY);
            }
        }
        if (display != null) {
            display.getRealMetrics(dm);
            screenWidth = Math.max(dm.widthPixels, 1);
            screenHeight = Math.max(dm.heightPixels, 1);
            screenDpi = dm.densityDpi > 0 ? dm.densityDpi : 320;
            float rate = display.getRefreshRate();
            screenRefreshHz = rate >= 24f ? Math.round(rate) : 60;
        } else {
            DisplayMetrics fallback = getResources().getDisplayMetrics();
            screenWidth = Math.max(fallback.widthPixels, 1080);
            screenHeight = Math.max(fallback.heightPixels, 1920);
            screenDpi = fallback.densityDpi > 0 ? fallback.densityDpi : 320;
            screenRefreshHz = 60;
        }
    }

    private void attachMediaProjectionInternal(int resultCode, Intent resultData) {
        MediaProjectionManager mpm = (MediaProjectionManager) getSystemService(MEDIA_PROJECTION_SERVICE);
        if (mpm == null) {
            lastError = "系统不支持 MediaProjection";
            return;
        }
        try {
            releaseProjectionInternal();
            MediaProjection mp = mpm.getMediaProjection(resultCode, resultData);
            if (mp == null) {
                lastError = "获取屏幕共享会话失败";
                return;
            }
            mp.registerCallback(projectionCallback, MAIN_HANDLER);
            mediaProjection = mp;
            projectionRequired = false;
            lastError = "";
            updateForegroundNotification();

            CaptureConfig pending = pendingCaptureConfig;
            if (pending != null && hostCoreRunning) {
                startCaptureInternal(pending);
            }
        } catch (Throwable t) {
            lastError = "初始化屏幕共享失败: " + t.getMessage();
            LimeLog.warning("PhoneHostService: getMediaProjection failed: " + t);
        }
    }

    private void releaseProjectionInternal() {
        MediaProjection mp = mediaProjection;
        mediaProjection = null;
        if (mp != null) {
            try {
                mp.unregisterCallback(projectionCallback);
            } catch (Throwable ignored) { }
            try {
                mp.stop();
            } catch (Throwable ignored) { }
        }
    }

    private void startHostCore() {
        if (!HostNativeBridge.isLoaded()) {
            lastError = "被控端原生引擎未加载";
            hostCoreRunning = false;
            broadcastSnapshot(HostSnapshot.idle(currentDeviceName, currentBasePort));
            return;
        }
        refreshDisplayMetrics();
        File dataDir = new File(getFilesDir(), "phone-host");
        if (!dataDir.exists()) {
            //noinspection ResultOfMethodCallIgnored
            dataDir.mkdirs();
        }

        localVideoFrames.set(0L);
        localAudioFrames.set(0L);
        localInputEvents.set(0L);
        pinRequested = false;
        pinClientInfo = "";
        projectionRequired = false;

        String res = HostNativeBridge.start(
                dataDir.getAbsolutePath(),
                currentDeviceName,
                currentBasePort,
                screenWidth,
                screenHeight,
                screenRefreshHz
        );

        String err = extractError(res);
        if (!TextUtils.isEmpty(err)) {
            lastError = err;
            hostCoreRunning = false;
            LimeLog.warning("PhoneHostService: HostNativeBridge.start error: " + err);
            refreshAndBroadcastStatus();
            return;
        }

        lastError = "";
        hostCoreRunning = true;
        if (reconfigureExecutor == null || reconfigureExecutor.isShutdown()) {
            reconfigureExecutor = createReconfigureExecutor();
        }
        lastObservedScreenWidth = screenWidth;
        lastObservedScreenHeight = screenHeight;
        HostNativeBridge.setHevcSupported(AndroidScreenEncoder.supportsHighResHevc());

        try {
            DisplayManager dm = (DisplayManager) getSystemService(DISPLAY_SERVICE);
            if (dm != null && !displayListenerRegistered) {
                dm.registerDisplayListener(displayListener, MAIN_HANDLER);
                displayListenerRegistered = true;
            }
        } catch (Throwable t) {
            LimeLog.warning("PhoneHostService: registerDisplayListener failed: " + t);
        }

        PiuLinkHostInputService inputService = PiuLinkHostInputService.getInstance();
        if (inputService != null) {
            inputService.updateScreenSize(screenWidth, screenHeight);
        }

        try {
            if (mdnsAdvertiser == null) {
                mdnsAdvertiser = new HostMdnsAdvertiser(this);
            }
            mdnsAdvertiser.start(currentDeviceName, currentBasePort);
        } catch (Throwable t) {
            LimeLog.warning("PhoneHostService: mDNS start failed: " + t);
        }

        try {
            if (clipboardBridge == null) {
                clipboardBridge = new HostClipboardBridge(this, text -> {
                    if (hostCoreRunning && text != null) {
                        HostNativeBridge.setClipboard(text);
                    }
                });
            }
            clipboardBridge.start();
        } catch (Throwable t) {
            LimeLog.warning("PhoneHostService: clipboard bridge start failed: " + t);
        }

        startEventPollLoop();
        MAIN_HANDLER.removeCallbacks(periodicStatusTask);
        MAIN_HANDLER.post(periodicStatusTask);
        updateForegroundNotification();
    }

    private void stopHostEverything() {
        hostCoreRunning = false;
        MAIN_HANDLER.removeCallbacks(periodicStatusTask);
        if (displayListenerRegistered) {
            try {
                DisplayManager dm = (DisplayManager) getSystemService(DISPLAY_SERVICE);
                if (dm != null) {
                    dm.unregisterDisplayListener(displayListener);
                }
            } catch (Throwable ignored) { }
            displayListenerRegistered = false;
        }
        ExecutorService exec = reconfigureExecutor;
        reconfigureExecutor = null;
        if (exec != null) {
            try {
                exec.shutdownNow();
            } catch (Throwable ignored) { }
        }
        stopEventPollLoop();
        stopCaptureInternal();
        pendingCaptureConfig = null;
        releaseProjectionInternal();

        if (mdnsAdvertiser != null) {
            try {
                mdnsAdvertiser.stop();
            } catch (Throwable ignored) { }
            mdnsAdvertiser = null;
        }
        if (clipboardBridge != null) {
            try {
                clipboardBridge.stop();
            } catch (Throwable ignored) { }
            clipboardBridge = null;
        }

        if (HostNativeBridge.isLoaded()) {
            try {
                HostNativeBridge.stop();
            } catch (Throwable t) {
                LimeLog.warning("PhoneHostService: HostNativeBridge.stop failed: " + t);
            }
        }

        NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        if (nm != null) {
            nm.cancel(PIN_NOTIFICATION_ID);
        }

        pinRequested = false;
        pinClientInfo = "";
        projectionRequired = false;
        broadcastSnapshot(HostSnapshot.idle(currentDeviceName, currentBasePort));
    }

    private void startEventPollLoop() {
        if (!pollActive.compareAndSet(false, true)) {
            return;
        }
        pollThread = new Thread(() -> {
            while (pollActive.get() && hostCoreRunning) {
                try {
                    String raw = HostNativeBridge.pollEvents(32);
                    if (!TextUtils.isEmpty(raw)) {
                        dispatchPolledEvents(raw);
                    }
                } catch (Throwable t) {
                    LimeLog.warning("PhoneHostService: pollEvents error: " + t);
                }
                try {
                    Thread.sleep(EVENT_POLL_INTERVAL_MS);
                } catch (InterruptedException ignored) {
                    break;
                }
            }
        }, "PiuLink-PhoneHost-EventPoll");
        pollThread.setDaemon(true);
        pollThread.start();
    }

    @SuppressWarnings("deprecation")
    private static Intent getResultDataExtra(Intent intent) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            return intent.getParcelableExtra(EXTRA_RESULT_DATA, Intent.class);
        }
        return intent.getParcelableExtra(EXTRA_RESULT_DATA);
    }

    private void stopEventPollLoop() {
        pollActive.set(false);
        Thread t = pollThread;
        pollThread = null;
        if (t != null) {
            t.interrupt();
            if (t != Thread.currentThread()) {
                try {
                    t.join(500L);
                } catch (InterruptedException ignored) {
                    Thread.currentThread().interrupt();
                }
            }
        }
    }

    private void dispatchPolledEvents(String rawJson) {
        String trimmed = rawJson.trim();
        if (trimmed.isEmpty() || "[]".equals(trimmed) || "{}".equals(trimmed)) {
            return;
        }
        try {
            JSONArray array;
            if (trimmed.startsWith("[")) {
                array = new JSONArray(trimmed);
            } else {
                JSONObject wrapper = new JSONObject(trimmed);
                array = wrapper.optJSONArray("events");
                if (array == null) {
                    array = new JSONArray();
                    array.put(wrapper);
                }
            }
            for (int i = 0; i < array.length(); i++) {
                Object item = array.opt(i);
                if (item instanceof JSONObject) {
                    handleSingleEvent((JSONObject) item);
                } else if (item instanceof String) {
                    handleNamedEvent((String) item, new JSONObject());
                }
            }
        } catch (Throwable t) {
            LimeLog.warning("PhoneHostService: failed to parse events JSON: " + t);
        }
    }

    private void handleSingleEvent(JSONObject obj) {
        String eventType = optStringAny(obj, "type", "event", "kind", "name");
        JSONObject payload = obj;

        if (TextUtils.isEmpty(eventType)) {
            // Support serde externally-tagged enum: { "StartCapture": { ... } }
            Iterator<String> keys = obj.keys();
            if (keys.hasNext()) {
                String onlyKey = keys.next();
                eventType = onlyKey;
                JSONObject nested = obj.optJSONObject(onlyKey);
                payload = nested != null ? nested : obj;
            }
        } else {
            JSONObject dataObj = obj.optJSONObject("data");
            if (dataObj == null) {
                dataObj = obj.optJSONObject("payload");
            }
            if (dataObj != null) {
                payload = dataObj;
            }
        }

        if (!TextUtils.isEmpty(eventType)) {
            handleNamedEvent(eventType, payload);
        }
    }

    private void handleNamedEvent(String type, JSONObject p) {
        switch (type) {
            case "StartCapture":
                handleStartCaptureEvent(p);
                break;
            case "StopCapture":
                pendingCaptureConfig = null;
                stopCaptureInternal();
                refreshAndBroadcastStatus();
                break;
            case "RequestIdr": {
                AndroidScreenEncoder enc = screenEncoder;
                if (enc != null) {
                    enc.requestKeyFrame();
                }
                break;
            }
            case "UpdateBitrate": {
                int kbps = optIntAny(p, 0, "bitrate_kbps", "bitrateKbps", "bitrate");
                AndroidScreenEncoder enc = screenEncoder;
                if (enc != null && kbps > 0) {
                    int clampedKbps = Math.max(500, Math.min(kbps, 200_000));
                    enc.updateBitrate(clampedKbps * 1000);
                }
                break;
            }
            case "PinRequested": {
                String info = optStringAny(p, "client_name", "clientName", "client", "peer", "remote_addr", "remoteAddr");
                pinRequested = true;
                pinClientInfo = info == null ? "" : info;
                showPinNotification(pinClientInfo);
                for (StatusListener l : LISTENERS) {
                    MAIN_HANDLER.post(() -> l.onPinRequested(pinClientInfo));
                }
                refreshAndBroadcastStatus();
                break;
            }
            case "ApprovalRequested": {
                String info = optStringAny(p, "client_name", "clientName", "client", "peer");
                showPinNotification(info == null ? "" : info);
                refreshAndBroadcastStatus();
                break;
            }
            case "InputMouseAbs": {
                localInputEvents.incrementAndGet();
                PiuLinkHostInputService input = PiuLinkHostInputService.getInstance();
                if (input != null) {
                    int x = optIntAny(p, 0, "x");
                    int y = optIntAny(p, 0, "y");
                    int refW = optIntAny(p, screenWidth, "ref_w", "refW", "ref_width", "width");
                    int refH = optIntAny(p, screenHeight, "ref_h", "refH", "ref_height", "height");
                    input.handleMouseAbs(x, y, refW, refH);
                }
                break;
            }
            case "InputMouseRel": {
                localInputEvents.incrementAndGet();
                PiuLinkHostInputService input = PiuLinkHostInputService.getInstance();
                if (input != null) {
                    int dx = optIntAny(p, 0, "dx", "delta_x", "deltaX");
                    int dy = optIntAny(p, 0, "dy", "delta_y", "deltaY");
                    input.handleMouseRel(dx, dy);
                }
                break;
            }
            case "InputMouseButton": {
                localInputEvents.incrementAndGet();
                PiuLinkHostInputService input = PiuLinkHostInputService.getInstance();
                if (input != null) {
                    boolean down = optBoolAny(p, false, "down", "pressed", "is_down");
                    int button = optIntAny(p, 1, "button", "btn");
                    input.handleMouseButton(down, button);
                }
                break;
            }
            case "InputMouseScroll": {
                localInputEvents.incrementAndGet();
                PiuLinkHostInputService input = PiuLinkHostInputService.getInstance();
                if (input != null) {
                    int clicks = optIntAny(p, 0, "clicks", "delta", "amount", "scroll");
                    input.handleMouseScroll(clicks);
                }
                break;
            }
            case "InputKey": {
                localInputEvents.incrementAndGet();
                PiuLinkHostInputService input = PiuLinkHostInputService.getInstance();
                if (input != null) {
                    int vkCode = optIntAny(p, 0, "vk_code", "vkCode", "key_code", "keyCode", "vk");
                    boolean down = optBoolAny(p, false, "down", "pressed", "is_down");
                    int modifiers = optIntAny(p, 0, "modifiers", "mods");
                    input.handleKeyEvent(vkCode, down, modifiers);
                }
                break;
            }
            case "InputText": {
                localInputEvents.incrementAndGet();
                PiuLinkHostInputService input = PiuLinkHostInputService.getInstance();
                if (input != null) {
                    String text = optStringAny(p, "text", "value", "content");
                    if (text != null) {
                        input.handleTextInput(text);
                    }
                }
                break;
            }
            case "InputTouch": {
                localInputEvents.incrementAndGet();
                PiuLinkHostInputService input = PiuLinkHostInputService.getInstance();
                if (input != null) {
                    int pointerId = optIntAny(p, 0, "pointer_id", "pointerId", "id");
                    int eventType = optIntAny(p, 0, "event_type", "eventType", "action");
                    float normX = (float) optDoubleAny(p, 0.0, "norm_x", "normX", "x");
                    float normY = (float) optDoubleAny(p, 0.0, "norm_y", "normY", "y");
                    input.handleTouch(pointerId, eventType, normX, normY);
                }
                break;
            }
            case "ClipboardText": {
                String text = optStringAny(p, "text", "content", "value");
                HostClipboardBridge cb = clipboardBridge;
                if (cb != null && text != null) {
                    MAIN_HANDLER.post(() -> cb.applyRemoteClipboard(text));
                }
                break;
            }
            default:
                break;
        }
    }

    private void handleStartCaptureEvent(JSONObject p) {
        refreshDisplayMetrics();
        int reqW = optIntAny(p, screenWidth, "width", "w");
        int reqH = optIntAny(p, screenHeight, "height", "h");
        int fps = optIntAny(p, DEFAULT_FPS, "fps", "refresh_hz", "refreshHz");
        int bitrateBps = optIntAny(p, 0, "bitrate_bps", "bitrateBps");
        if (bitrateBps <= 0) {
            int bitrateKbps = optIntAny(p, 0, "bitrate_kbps", "bitrateKbps", "bitrate");
            bitrateBps = bitrateKbps > 0 ? bitrateKbps * 1000 : DEFAULT_BITRATE_BPS;
        }
        String codec = optStringAny(p, "codec", "video_codec", "videoCodec");
        if (TextUtils.isEmpty(codec)) {
            codec = "h264";
        }
        CaptureConfig config = new CaptureConfig(
                reqW > 0 ? reqW : screenWidth,
                reqH > 0 ? reqH : screenHeight,
                fps > 0 ? fps : DEFAULT_FPS,
                bitrateBps,
                codec
        );
        pendingCaptureConfig = config;

        if (mediaProjection == null) {
            projectionRequired = true;
            for (StatusListener l : LISTENERS) {
                MAIN_HANDLER.post(l::onProjectionRequired);
            }
            refreshAndBroadcastStatus();
            return;
        }

        startCaptureInternal(config);
        refreshAndBroadcastStatus();
    }

    private void startCaptureInternal(CaptureConfig config) {
        synchronized (captureLock) {
            MediaProjection mp = mediaProjection;
            if (mp == null) {
                projectionRequired = true;
                return;
            }
            if (capturing && screenEncoder != null) {
                // Android 14+ revokes a MediaProjection token if VirtualDisplay is torn down and recreated.
                // Reuse the live encoder, sync bitrate/orientation, and immediately force an IDR keyframe.
                int nextBitrate = Math.max(500_000, config.bitrateBps);
                screenEncoder.updateBitrate(nextBitrate);
                screenEncoder.reconfigureSize(evenDimension(screenWidth), evenDimension(screenHeight));
                PiuLinkHostInputService inputService = PiuLinkHostInputService.getInstance();
                if (inputService != null) {
                    inputService.updateDisplayGeometry(
                            screenWidth,
                            screenHeight,
                            screenEncoder.getEncodedWidth(),
                            screenEncoder.getEncodedHeight());
                }
                if (HostNativeBridge.isLoaded()) {
                    int fps = Math.max(15, Math.min(config.fps, 120));
                    HostNativeBridge.updateScreen(
                            screenEncoder.getEncodedWidth(),
                            screenEncoder.getEncodedHeight(),
                            fps);
                }
                screenEncoder.requestKeyFrame();
                return;
            }
            stopCaptureLocked();

            int srcW = evenDimension(screenWidth);
            int srcH = evenDimension(screenHeight);
            int boundW = evenDimension(config.width > 0 ? config.width : srcW);
            int boundH = evenDimension(config.height > 0 ? config.height : srcH);
            if ((srcH > srcW) != (boundH > boundW)) {
                int tmp = boundW;
                boundW = boundH;
                boundH = tmp;
            }
            int[] aligned = AndroidScreenEncoder.computeAlignedSize(srcW, srcH, boundW, boundH);
            int width = aligned[0];
            int height = aligned[1];
            int fps = Math.max(15, Math.min(config.fps, 120));
            int bitrate = Math.max(500_000, config.bitrateBps);

            PiuLinkHostInputService inputService = PiuLinkHostInputService.getInstance();
            if (inputService != null) {
                inputService.updateScreenSize(screenWidth, screenHeight);
            }
            if (HostNativeBridge.isLoaded()) {
                HostNativeBridge.updateScreen(width, height, fps);
            }

            try {
                final java.util.concurrent.atomic.AtomicLong debugFrameCount = new java.util.concurrent.atomic.AtomicLong(0);
                AndroidScreenEncoder encoder = new AndroidScreenEncoder(
                        mp, width, height, screenDpi, fps, bitrate, config.codec,
                        (data, offset, length, isKeyFrame, ptsUs) -> {
                            boolean pushed = hostCoreRunning && HostNativeBridge.pushVideo(data, offset, length, isKeyFrame, ptsUs);
                            long idx = debugFrameCount.incrementAndGet();
                            if (idx <= 5 || idx % 120 == 0) {
                                android.util.Log.i("PhoneHostService", "videoFrame#" + idx + " len=" + length + " key=" + isKeyFrame + " pushed=" + pushed);
                            }
                            if (pushed) {
                                localVideoFrames.incrementAndGet();
                            }
                        }
                );
                if (!encoder.start()) {
                    lastError = "启动屏幕编码器失败，请重试或重新授权屏幕共享";
                    LimeLog.warning("PhoneHostService: encoder.start() returned false");
                    stopCaptureLocked();
                    return;
                }
                screenEncoder = encoder;
                PiuLinkHostInputService liveInput = PiuLinkHostInputService.getInstance();
                if (liveInput != null) {
                    liveInput.updateDisplayGeometry(
                            screenWidth,
                            screenHeight,
                            encoder.getEncodedWidth(),
                            encoder.getEncodedHeight());
                }
                if (HostNativeBridge.isLoaded()) {
                    HostNativeBridge.updateScreen(
                            encoder.getEncodedWidth(),
                            encoder.getEncodedHeight(),
                            fps);
                }

                try {
                    AndroidAudioCapturer capturer = new AndroidAudioCapturer(
                            mp,
                            (data, offset, length) -> {
                                if (hostCoreRunning && HostNativeBridge.pushAudioOpus(data, offset, length)) {
                                    localAudioFrames.incrementAndGet();
                                }
                            }
                    );
                    capturer.start();
                    audioCapturer = capturer;
                } catch (Throwable audioErr) {
                    LimeLog.warning("PhoneHostService: audio capture unavailable: " + audioErr);
                }

                capturing = true;
                projectionRequired = false;
                lastError = "";
                updateForegroundNotification();
            } catch (Throwable t) {
                lastError = "启动屏幕编码器失败: " + t.getMessage();
                LimeLog.warning("PhoneHostService: startCapture failed: " + t);
                stopCaptureLocked();
            }
        }
    }

    private void stopCaptureInternal() {
        synchronized (captureLock) {
            stopCaptureLocked();
        }
        updateForegroundNotification();
    }

    private void stopCaptureLocked() {
        capturing = false;
        AndroidScreenEncoder enc = screenEncoder;
        screenEncoder = null;
        if (enc != null) {
            try {
                enc.stop();
            } catch (Throwable ignored) { }
        }
        AndroidAudioCapturer aud = audioCapturer;
        audioCapturer = null;
        if (aud != null) {
            try {
                aud.stop();
            } catch (Throwable ignored) { }
        }
    }

    private void refreshAndBroadcastStatus() {
        String raw = null;
        if (HostNativeBridge.isLoaded()) {
            try {
                raw = HostNativeBridge.status();
            } catch (Throwable t) {
                LimeLog.warning("PhoneHostService: status() failed: " + t);
            }
        }
        HostSnapshot snap = parseStatusSnapshot(raw);
        broadcastSnapshot(snap);
    }

    private HostSnapshot parseStatusSnapshot(String rawJson) {
        boolean running = hostCoreRunning;
        boolean streaming = capturing;
        boolean pinPending = pinRequested;
        String deviceName = currentDeviceName;
        int basePort = currentBasePort;
        String fingerprint = "";
        String inviteCode = "";
        boolean inviteActive = false;
        int width = screenWidth;
        int height = screenHeight;
        int refreshHz = screenRefreshHz;
        long videoFrames = localVideoFrames.get();
        long audioFrames = localAudioFrames.get();
        long inputEvents = localInputEvents.get();

        if (!TextUtils.isEmpty(rawJson)) {
            try {
                JSONObject obj = new JSONObject(rawJson);
                if (obj.has("running")) {
                    running = obj.optBoolean("running", running);
                }
                if (obj.has("streaming") || obj.has("capturing") || obj.has("active_session")) {
                    streaming = optBoolAny(obj, streaming, "streaming", "capturing", "active_session");
                }
                if (obj.has("pin_pending") || obj.has("pinPending") || obj.has("awaiting_pin")) {
                    pinPending = pinPending || optBoolAny(obj, false, "pin_pending", "pinPending", "awaiting_pin");
                }
                String parsedName = optStringAny(obj, "device_name", "deviceName", "name");
                if (!TextUtils.isEmpty(parsedName)) {
                    deviceName = parsedName;
                }
                int parsedPort = optIntAny(obj, 0, "base_port", "basePort", "port");
                if (isValidPort(parsedPort)) {
                    basePort = parsedPort;
                }
                String fp = optStringAny(obj, "fingerprint", "cert_fingerprint", "sha256", "sha256_fingerprint");
                if (!TextUtils.isEmpty(fp)) {
                    fingerprint = fp;
                }
                String inv = optStringAny(obj, "invite_code", "inviteCode", "invite", "p2p_invite");
                if (!TextUtils.isEmpty(inv)) {
                    inviteCode = inv;
                    inviteActive = true;
                }
                if (obj.has("invite_active") || obj.has("inviteActive")) {
                    inviteActive = optBoolAny(obj, inviteActive, "invite_active", "inviteActive");
                }
                int w = optIntAny(obj, 0, "screen_width", "screenWidth", "width");
                int h = optIntAny(obj, 0, "screen_height", "screenHeight", "height");
                int hz = optIntAny(obj, 0, "refresh_hz", "refreshHz", "fps");
                if (w > 0) width = w;
                if (h > 0) height = h;
                if (hz > 0) refreshHz = hz;

                long vf = optLongAny(obj, -1L, "video_frames", "videoFrames", "video_frames_sent", "sent_video_frames");
                long af = optLongAny(obj, -1L, "audio_frames", "audioFrames", "audio_frames_sent", "sent_audio_frames");
                long ie = optLongAny(obj, -1L, "input_events", "inputEvents", "received_input_events");
                if (vf >= 0) videoFrames = Math.max(videoFrames, vf);
                if (af >= 0) audioFrames = Math.max(audioFrames, af);
                if (ie >= 0) inputEvents = Math.max(inputEvents, ie);
            } catch (Throwable ignored) { }
        }

        return new HostSnapshot(
                running,
                streaming,
                mediaProjection != null,
                projectionRequired,
                pinPending,
                pinClientInfo,
                deviceName,
                basePort,
                fingerprint,
                inviteCode,
                inviteActive,
                width,
                height,
                refreshHz,
                videoFrames,
                audioFrames,
                inputEvents,
                lastError
        );
    }

    private void broadcastSnapshot(HostSnapshot snapshot) {
        latestSnapshot = snapshot;
        for (StatusListener l : LISTENERS) {
            MAIN_HANDLER.post(() -> l.onHostStateChanged(snapshot));
        }
    }

    private static int evenDimension(int value) {
        int clamped = Math.max(16, value);
        return (clamped & ~1);
    }

    private static String extractError(String rawJson) {
        if (TextUtils.isEmpty(rawJson)) {
            return "";
        }
        try {
            JSONObject obj = new JSONObject(rawJson);
            if (obj.has("ok") && !obj.optBoolean("ok", true)) {
                String msg = optStringAny(obj, "error", "message", "msg");
                return TextUtils.isEmpty(msg) ? "启动失败" : msg;
            }
            String err = optStringAny(obj, "error");
            return err == null ? "" : err;
        } catch (Throwable ignored) {
            return "";
        }
    }

    private static String optStringAny(JSONObject obj, String... keys) {
        for (String key : keys) {
            if (obj.has(key) && !obj.isNull(key)) {
                String val = obj.optString(key, "");
                if (!TextUtils.isEmpty(val)) {
                    return val;
                }
            }
        }
        return "";
    }

    private static int optIntAny(JSONObject obj, int fallback, String... keys) {
        for (String key : keys) {
            if (obj.has(key) && !obj.isNull(key)) {
                return obj.optInt(key, fallback);
            }
        }
        return fallback;
    }

    private static long optLongAny(JSONObject obj, long fallback, String... keys) {
        for (String key : keys) {
            if (obj.has(key) && !obj.isNull(key)) {
                return obj.optLong(key, fallback);
            }
        }
        return fallback;
    }

    private static double optDoubleAny(JSONObject obj, double fallback, String... keys) {
        for (String key : keys) {
            if (obj.has(key) && !obj.isNull(key)) {
                return obj.optDouble(key, fallback);
            }
        }
        return fallback;
    }

    private static boolean optBoolAny(JSONObject obj, boolean fallback, String... keys) {
        for (String key : keys) {
            if (obj.has(key) && !obj.isNull(key)) {
                return obj.optBoolean(key, fallback);
            }
        }
        return fallback;
    }
}
