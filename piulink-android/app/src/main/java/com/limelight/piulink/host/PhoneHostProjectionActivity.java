package com.limelight.piulink.host;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.media.projection.MediaProjectionManager;
import android.os.Bundle;
import android.widget.Toast;

/**
 * Transparent trampoline Activity that requests MediaProjection consent
 * and forwards the token to {@link PhoneHostService}.
 */
public final class PhoneHostProjectionActivity extends Activity {
    public static final String EXTRA_MODE = "projection_mode";
    public static final String MODE_START = "start";
    public static final String MODE_ATTACH = "attach";

    private static final int REQUEST_MEDIA_PROJECTION = 48101;
    private static final String STATE_REQUESTED = "projection_requested";

    private boolean requested;

    public static void launchForStart(Context context, String deviceName, int basePort) {
        Intent intent = new Intent(context, PhoneHostProjectionActivity.class);
        intent.putExtra(EXTRA_MODE, MODE_START);
        intent.putExtra(PhoneHostService.EXTRA_DEVICE_NAME, deviceName);
        intent.putExtra(PhoneHostService.EXTRA_BASE_PORT, basePort);
        if (!(context instanceof Activity)) {
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        }
        context.startActivity(intent);
    }

    public static void launchForAttach(Context context) {
        Intent intent = new Intent(context, PhoneHostProjectionActivity.class);
        intent.putExtra(EXTRA_MODE, MODE_ATTACH);
        if (!(context instanceof Activity)) {
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        }
        context.startActivity(intent);
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        overridePendingTransition(0, 0);
        requested = savedInstanceState != null && savedInstanceState.getBoolean(STATE_REQUESTED, false);
        if (!requested) {
            requestScreenCapture();
        }
    }

    @Override
    protected void onSaveInstanceState(Bundle outState) {
        super.onSaveInstanceState(outState);
        outState.putBoolean(STATE_REQUESTED, requested);
    }

    private void requestScreenCapture() {
        MediaProjectionManager mpm = (MediaProjectionManager) getSystemService(MEDIA_PROJECTION_SERVICE);
        if (mpm == null) {
            Toast.makeText(this, "当前设备不支持屏幕共享权限", Toast.LENGTH_SHORT).show();
            finishSilently();
            return;
        }
        try {
            requested = true;
            startActivityForResult(mpm.createScreenCaptureIntent(), REQUEST_MEDIA_PROJECTION);
        } catch (Throwable t) {
            Toast.makeText(this, "无法发起屏幕共享授权", Toast.LENGTH_SHORT).show();
            finishSilently();
        }
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode != REQUEST_MEDIA_PROJECTION) {
            return;
        }
        if (resultCode == RESULT_OK && data != null) {
            String mode = getIntent().getStringExtra(EXTRA_MODE);
            if (MODE_ATTACH.equals(mode)) {
                PhoneHostService.attachProjection(this, resultCode, data);
            } else {
                String deviceName = getIntent().getStringExtra(PhoneHostService.EXTRA_DEVICE_NAME);
                int basePort = getIntent().getIntExtra(
                        PhoneHostService.EXTRA_BASE_PORT,
                        PhoneHostService.getSavedBasePort(this)
                );
                PhoneHostService.startService(this, deviceName, basePort, resultCode, data);
            }
        } else {
            Toast.makeText(this, "已取消屏幕共享授权", Toast.LENGTH_SHORT).show();
        }
        finishSilently();
    }

    private void finishSilently() {
        finish();
        overridePendingTransition(0, 0);
    }
}
