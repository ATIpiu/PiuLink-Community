package com.limelight.piulink;

import android.view.View;
import com.journeyapps.barcodescanner.CaptureActivity;
import com.journeyapps.barcodescanner.DecoratedBarcodeView;
import com.limelight.R;
import com.limelight.utils.UiHelper;

public final class InviteScanActivity extends CaptureActivity {
    @Override protected void attachBaseContext(android.content.Context base) {
        super.attachBaseContext(base);
        applyOverrideConfiguration(UiHelper.themeOverride(base));
    }

    @Override protected DecoratedBarcodeView initializeContent() {
        UiHelper.setLocale(this);
        setContentView(R.layout.invite_scan);
        findViewById(R.id.scanBack).setOnClickListener(v -> finish());
        DecoratedBarcodeView camera = findViewById(R.id.inviteCamera);
        camera.getStatusView().setVisibility(View.GONE);
        return camera;
    }
}
