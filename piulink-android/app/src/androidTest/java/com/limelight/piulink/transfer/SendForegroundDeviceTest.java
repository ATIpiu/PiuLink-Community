package com.limelight.piulink.transfer;

import static org.junit.Assert.*;
import android.app.ActivityManager;
import android.content.*;
import android.os.SystemClock;
import androidx.test.platform.app.InstrumentationRegistry;
import com.limelight.preferences.AddComputerManually;
import org.junit.Test;

public class SendForegroundDeviceTest {
    private boolean foreground(Context app) {
        ActivityManager manager = (ActivityManager) app.getSystemService(Context.ACTIVITY_SERVICE);
        for (ActivityManager.RunningServiceInfo s : manager.getRunningServices(100)) {
            if (s.service.getClassName().equals(FileSendService.class.getName())) return s.foreground;
        }
        return false;
    }
    private void await(Context app, boolean expected) {
        long deadline = SystemClock.elapsedRealtime() + 4000;
        while (SystemClock.elapsedRealtime() < deadline && foreground(app) != expected) SystemClock.sleep(50);
        assertEquals(expected, foreground(app));
    }

    @Test public void overlappingSendersSurviveBackgroundAndStopOnce() {
        var runner = InstrumentationRegistry.getInstrumentation();
        Context app = runner.getTargetContext();
        var activity = runner.startActivitySync(new Intent(app, AddComputerManually.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        try (FileSendService.Lease a = FileSendService.begin(app);
             FileSendService.Lease b = FileSendService.begin(app)) {
            await(app, true);
            runner.runOnMainSync(activity::finish);
            a.close();
            a.close();
            SystemClock.sleep(200);
            assertTrue(foreground(app));
        } finally {
            runner.runOnMainSync(activity::finish);
        }
        await(app, false);
    }
}
