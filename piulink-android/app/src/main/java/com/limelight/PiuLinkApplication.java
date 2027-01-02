package com.limelight;

import android.app.Activity;
import android.app.Application;

import java.util.HashSet;
import java.util.Set;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public final class PiuLinkApplication extends Application {
    // Both activity lifecycle events and session cleanup notifications run on the main thread.
    private final Set<AppView> resumedAppLists = new HashSet<>();
    private final ExecutorService rustInitExecutor = Executors.newSingleThreadExecutor(r -> {
        Thread t = new Thread(r, "PiuLink-RustInit");
        t.setDaemon(true);
        return t;
    });
    private int visibleActivities;
    private int resumedActivities;

    void refreshRunningAppForHost(String hostUuid) {
        for (AppView appList : resumedAppLists) {
            appList.refreshRunningAppForHost(hostUuid);
        }
    }

    @Override
    public void onCreate() {
        super.onCreate();
        HudPreferences.migrate(
                android.preference.PreferenceManager.getDefaultSharedPreferences(this));
        DiagnosticReport.install(this);
        LimeLog.initialize(this);
        final Application appContext = this;
        com.limelight.piulink.PiuLinkRustBridge.setAppContext(appContext);
        rustInitExecutor.execute(() -> {
            com.limelight.piulink.PiuLinkRustBridge.initializeAndProbe(appContext);
            if (BuildConfig.DEBUG) {
                com.limelight.piulink.PiuLinkRustBridge.runSelfTest(appContext);
            }
        });
        registerActivityLifecycleCallbacks(new ActivityLifecycleCallbacks() {
            public void onActivityResumed(Activity activity) {
                resumedActivities++;
                if (activity instanceof AppView) resumedAppLists.add((AppView) activity);
                com.limelight.piulink.transfer.FileReceiveService.onAppResumed(activity);
                com.limelight.computers.P2pKeepAliveService.ensureRunning(activity);
            }
            public void onActivityCreated(android.app.Activity a, android.os.Bundle b) { }
            public void onActivityStarted(android.app.Activity a) {
                if (++visibleActivities == 1) com.limelight.computers.P2pKeepAliveService.setAppVisible(true);
            }
            public void onActivityPaused(Activity activity) {
                resumedAppLists.remove(activity);
                if (resumedActivities > 0 && --resumedActivities == 0) {
                    com.limelight.piulink.transfer.FileReceiveService.setAppInForeground(false);
                }
            }
            public void onActivityStopped(android.app.Activity a) {
                if (--visibleActivities == 0) com.limelight.computers.P2pKeepAliveService.setAppVisible(false);
            }
            public void onActivitySaveInstanceState(android.app.Activity a, android.os.Bundle b) { }
            public void onActivityDestroyed(android.app.Activity a) { }
        });
    }
}
