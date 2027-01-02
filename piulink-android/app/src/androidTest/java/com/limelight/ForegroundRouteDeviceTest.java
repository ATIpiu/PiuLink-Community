package com.limelight;

import android.app.Instrumentation;
import android.content.Context;
import android.content.Intent;
import androidx.test.platform.app.InstrumentationRegistry;
import androidx.test.uiautomator.By;
import androidx.test.uiautomator.UiDevice;
import androidx.test.uiautomator.UiObject2;
import androidx.test.uiautomator.Until;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.ComputerDetails.AddressTuple;
import com.limelight.piulink.InviteScanActivity;
import org.junit.Test;
import java.util.ArrayList;
import java.util.Arrays;
import static org.junit.Assert.*;

public final class ForegroundRouteDeviceTest {
    @Test public void diagnosticRoutesPreferTheLiveTunnelAndExcludeStaleLoopbacks() {
        ComputerDetails pc = new ComputerDetails();
        pc.activeAddress = new AddressTuple("127.2.3.4", 48989);
        pc.localAddress = pc.manualAddress = new AddressTuple("192.0.2.7", 48989);
        pc.remoteAddress = new AddressTuple("198.51.100.8", 48989);
        pc.ipv6Address = new AddressTuple("2001:db8::1", 48989);
        assertEquals(Arrays.asList("127.6.7.8", "192.0.2.7", "198.51.100.8", "2001:db8::1"),
                new ArrayList<>(addresses(pc, new AddressTuple("127.6.7.8", 48989))));
        assertEquals(Arrays.asList("192.0.2.7", "198.51.100.8", "2001:db8::1"),
                new ArrayList<>(addresses(pc, null)));
    }

    private ArrayList<String> addresses(ComputerDetails pc, AddressTuple tunnel) {
        ArrayList<String> result = new ArrayList<>();
        for (AddressTuple route : DiagnosticReport.diagnosticRoutes(pc, tunnel)) result.add(route.address);
        return result;
    }

    @Test public void cameraDenialKeepsGalleryAvailable() {
        Instrumentation inst = InstrumentationRegistry.getInstrumentation();
        Context context = inst.getTargetContext();
        if (android.os.Build.VERSION.SDK_INT < 23 ||
                context.checkSelfPermission(android.Manifest.permission.CAMERA)
                        == android.content.pm.PackageManager.PERMISSION_GRANTED) return;
        UiDevice device = UiDevice.getInstance(inst);
        InviteScanActivity scanner = (InviteScanActivity) inst.startActivitySync(
                new Intent(context, InviteScanActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        try {
            // The second request can expose the platform's "deny and
            // don't ask again" control instead of the first-run deny button.
            UiObject2 deny = device.wait(Until.findObject(By.res(java.util.regex.Pattern.compile(
                    "com[.](android|google[.]android)[.]permissioncontroller:id/permission_deny(_and_dont_ask_again)?_button"))), 3500);
            if (deny != null) deny.click();
            assertTrue(device.wait(Until.hasObject(By.res(context.getPackageName(), "scanPermissionGallery")), 4500));
            assertFalse(scanner.isFinishing());
        } finally {
            inst.runOnMainSync(scanner::finish);
        }
    }
}
