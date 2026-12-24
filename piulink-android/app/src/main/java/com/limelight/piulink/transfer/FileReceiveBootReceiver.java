package com.limelight.piulink.transfer;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.os.Build;

import com.limelight.LimeLog;

/** Restores the approved file receiver after an app upgrade or pre-API-31 reboot. */
public final class FileReceiveBootReceiver extends BroadcastReceiver {
    @Override
    public void onReceive(Context context, Intent intent) {
        if (context == null || intent == null) return;
        Context appCtx = context.getApplicationContext();
        String action = intent.getAction();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && Intent.ACTION_BOOT_COMPLETED.equals(action)) {
            // Android 12+ forbids starting connectedDevice foreground services from BOOT_COMPLETED;
            // defer start until the user opens the app or connects to a host.
            appCtx.getSharedPreferences("file_transfer", Context.MODE_PRIVATE)
                    .edit().putBoolean("receiver_deferred_on_boot", true).apply();
            LimeLog.info("FileReceiveBootReceiver: deferred connectedDevice foreground start on Android 12+ boot");
            return;
        }
        FileReceiveService.start(appCtx);
    }
}
