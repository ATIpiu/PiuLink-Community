package com.limelight.piulink;

import android.Manifest;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.net.Uri;
import android.os.Bundle;
import android.provider.Settings;
import android.view.KeyEvent;
import android.view.View;
import android.widget.Button;
import android.widget.Toast;

import androidx.core.app.ActivityCompat;
import androidx.core.content.ContextCompat;

import com.google.zxing.BarcodeFormat;
import com.google.zxing.BinaryBitmap;
import com.google.zxing.DecodeHintType;
import com.google.zxing.MultiFormatReader;
import com.google.zxing.RGBLuminanceSource;
import com.google.zxing.Result;
import com.google.zxing.ResultPoint;
import com.google.zxing.client.android.Intents;
import com.google.zxing.common.HybridBinarizer;
import com.journeyapps.barcodescanner.BarcodeCallback;
import com.journeyapps.barcodescanner.BarcodeResult;
import com.journeyapps.barcodescanner.DecoratedBarcodeView;
import com.journeyapps.barcodescanner.DefaultDecoderFactory;
import com.limelight.R;
import com.limelight.utils.FluidMotion;
import com.limelight.utils.ThemedActivity;
import com.limelight.utils.UiHelper;

import java.io.InputStream;
import java.util.Collections;
import java.util.EnumMap;
import java.util.List;
import java.util.Map;

public final class InviteScanActivity extends ThemedActivity {
    private static final int REQUEST_PICK_QR_IMAGE = 0x5152;
    private static final int REQUEST_CAMERA_PERMISSION = 0x5153;
    private static final String STATE_REQUESTED_ONCE = "camera_permission_requested_once";
    private static final String STATE_DENIED_ONCE = "camera_permission_denied_once";
    private static final int MAX_DECODE_DIM = 1600;

    private DecoratedBarcodeView camera;
    private View permissionPanel;
    private Button permissionActionButton;
    private View scanInviteHint;
    private boolean cameraResumed;
    private boolean resultDelivered;
    private boolean permissionRequestedOnce;
    private boolean permissionDeniedOnce;
    private boolean openSettingsOnAction;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        UiHelper.setLocale(this);
        if (savedInstanceState != null) {
            permissionRequestedOnce = savedInstanceState.getBoolean(STATE_REQUESTED_ONCE, false);
            permissionDeniedOnce = savedInstanceState.getBoolean(STATE_DENIED_ONCE, false);
        }
        setContentView(R.layout.invite_scan);

        View back = findViewById(R.id.scanBack);
        back.setOnClickListener(v -> finish());
        FluidMotion.installPressSpring(back);

        View gallery = findViewById(R.id.scanGallery);
        if (gallery != null) {
            gallery.setOnClickListener(v -> openGalleryPicker());
            FluidMotion.installPressSpring(gallery);
        }

        permissionPanel = findViewById(R.id.scanPermissionPanel);
        permissionActionButton = findViewById(R.id.scanPermissionAction);
        View permissionGalleryButton = findViewById(R.id.scanPermissionGallery);
        scanInviteHint = findViewById(R.id.scanInviteHint);

        if (permissionActionButton != null) {
            permissionActionButton.setOnClickListener(v -> {
                if (openSettingsOnAction) {
                    openAppPermissionSettings();
                } else {
                    requestCameraPermission();
                }
            });
            FluidMotion.installPressSpring(permissionActionButton);
        }
        if (permissionGalleryButton != null) {
            permissionGalleryButton.setOnClickListener(v -> openGalleryPicker());
            FluidMotion.installPressSpring(permissionGalleryButton);
        }

        camera = findViewById(R.id.inviteCamera);
        camera.getStatusView().setVisibility(View.GONE);
        Map<DecodeHintType, Object> hints = new EnumMap<>(DecodeHintType.class);
        hints.put(DecodeHintType.TRY_HARDER, Boolean.TRUE);
        camera.getBarcodeView().setDecoderFactory(new DefaultDecoderFactory(
                Collections.singletonList(BarcodeFormat.QR_CODE), hints, null, 0));
        if (getIntent() != null) {
            camera.initializeFromIntent(getIntent());
        }
        camera.decodeContinuous(new BarcodeCallback() {
            @Override
            public void barcodeResult(BarcodeResult result) {
                if (resultDelivered || result == null) return;
                String text = result.getText();
                if (text == null || text.isEmpty()) return;
                deliverScanResult(text);
            }

            @Override
            public void possibleResultPoints(List<ResultPoint> resultPoints) {
            }
        });
    }

    @Override
    protected void onSaveInstanceState(Bundle outState) {
        outState.putBoolean(STATE_REQUESTED_ONCE, permissionRequestedOnce);
        outState.putBoolean(STATE_DENIED_ONCE, permissionDeniedOnce);
        super.onSaveInstanceState(outState);
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (hasCameraPermission()) {
            showCameraPreviewAndResume();
        } else {
            showPermissionDeniedState();
            if (!permissionRequestedOnce) {
                permissionRequestedOnce = true;
                requestCameraPermission();
            }
        }
    }

    @Override
    protected void onPause() {
        pauseCameraPreview();
        super.onPause();
    }

    @Override
    public boolean onKeyDown(int keyCode, KeyEvent event) {
        return (camera != null && cameraResumed && camera.onKeyDown(keyCode, event))
                || super.onKeyDown(keyCode, event);
    }

    private boolean hasCameraPermission() {
        return ContextCompat.checkSelfPermission(this, Manifest.permission.CAMERA)
                == PackageManager.PERMISSION_GRANTED;
    }

    private void requestCameraPermission() {
        ActivityCompat.requestPermissions(this,
                new String[]{Manifest.permission.CAMERA}, REQUEST_CAMERA_PERMISSION);
    }

    private void openAppPermissionSettings() {
        try {
            Intent settings = new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                    Uri.fromParts("package", getPackageName(), null));
            startActivity(settings);
        } catch (Exception ignored) {
            requestCameraPermission();
        }
    }

    private void showCameraPreviewAndResume() {
        if (permissionPanel != null) permissionPanel.setVisibility(View.GONE);
        if (scanInviteHint != null) scanInviteHint.setVisibility(View.VISIBLE);
        if (camera != null) {
            camera.setVisibility(View.VISIBLE);
            if (!cameraResumed && !resultDelivered) {
                camera.resume();
                cameraResumed = true;
            }
        }
    }

    private void pauseCameraPreview() {
        if (camera != null && cameraResumed) {
            camera.pause();
            cameraResumed = false;
        }
    }

    private void showPermissionDeniedState() {
        pauseCameraPreview();
        if (camera != null) camera.setVisibility(View.INVISIBLE);
        if (scanInviteHint != null) scanInviteHint.setVisibility(View.INVISIBLE);
        if (permissionPanel != null) permissionPanel.setVisibility(View.VISIBLE);
        openSettingsOnAction = permissionDeniedOnce
                && !ActivityCompat.shouldShowRequestPermissionRationale(this, Manifest.permission.CAMERA);
        if (permissionActionButton != null) {
            permissionActionButton.setText(openSettingsOnAction
                    ? R.string.scan_camera_permission_settings
                    : R.string.scan_camera_permission_grant);
        }
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode != REQUEST_CAMERA_PERMISSION) return;
        if (grantResults != null && grantResults.length > 0
                && grantResults[0] == PackageManager.PERMISSION_GRANTED) {
            permissionDeniedOnce = false;
            showCameraPreviewAndResume();
        } else {
            permissionDeniedOnce = true;
            showPermissionDeniedState();
        }
    }

    private void deliverScanResult(String decoded) {
        if (resultDelivered || isFinishing() || isDestroyed()) return;
        resultDelivered = true;
        pauseCameraPreview();
        Intent result = new Intent();
        result.putExtra(Intents.Scan.RESULT, decoded);
        setResult(RESULT_OK, result);
        finish();
    }

    private void openGalleryPicker() {
        Intent pick = new Intent(Intent.ACTION_OPEN_DOCUMENT);
        pick.addCategory(Intent.CATEGORY_OPENABLE);
        pick.setType("image/*");
        try {
            startActivityForResult(pick, REQUEST_PICK_QR_IMAGE);
        } catch (Exception ignored) {
            Intent fallback = new Intent(Intent.ACTION_GET_CONTENT);
            fallback.setType("image/*");
            startActivityForResult(fallback, REQUEST_PICK_QR_IMAGE);
        }
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        if (requestCode == REQUEST_PICK_QR_IMAGE) {
            if (resultCode == RESULT_OK && data != null && data.getData() != null) {
                decodeFromGalleryAsync(data.getData());
            }
            return;
        }
        super.onActivityResult(requestCode, resultCode, data);
    }

    private void decodeFromGalleryAsync(Uri uri) {
        new Thread(() -> {
            String decoded = decodeQrUri(uri);
            runOnUiThread(() -> {
                if (isFinishing() || isDestroyed()) return;
                if (decoded != null && !decoded.isEmpty()) {
                    deliverScanResult(decoded);
                } else {
                    Toast.makeText(this, R.string.scan_gallery_no_qr, Toast.LENGTH_LONG).show();
                }
            });
        }, "piulink-qr-gallery").start();
    }

    private String decodeQrUri(Uri uri) {
        Bitmap bitmap = null;
        try {
            BitmapFactory.Options bounds = new BitmapFactory.Options();
            bounds.inJustDecodeBounds = true;
            try (InputStream in = getContentResolver().openInputStream(uri)) {
                if (in == null) return null;
                BitmapFactory.decodeStream(in, null, bounds);
            }
            if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null;
            int sample = 1;
            while (Math.max(bounds.outWidth / sample, bounds.outHeight / sample) > MAX_DECODE_DIM) {
                sample *= 2;
            }
            BitmapFactory.Options opts = new BitmapFactory.Options();
            opts.inSampleSize = sample;
            opts.inPreferredConfig = Bitmap.Config.ARGB_8888;
            try (InputStream in = getContentResolver().openInputStream(uri)) {
                if (in == null) return null;
                bitmap = BitmapFactory.decodeStream(in, null, opts);
            }
            if (bitmap == null) return null;
            int w = bitmap.getWidth();
            int h = bitmap.getHeight();
            int[] pixels = new int[w * h];
            bitmap.getPixels(pixels, 0, w, 0, 0, w, h);
            RGBLuminanceSource source = new RGBLuminanceSource(w, h, pixels);
            BinaryBitmap binary = new BinaryBitmap(new HybridBinarizer(source));
            Map<DecodeHintType, Object> hints = new EnumMap<>(DecodeHintType.class);
            hints.put(DecodeHintType.POSSIBLE_FORMATS, Collections.singletonList(BarcodeFormat.QR_CODE));
            hints.put(DecodeHintType.TRY_HARDER, Boolean.TRUE);
            MultiFormatReader reader = new MultiFormatReader();
            reader.setHints(hints);
            Result result = reader.decodeWithState(binary);
            return result != null ? result.getText() : null;
        } catch (Exception ignored) {
            return null;
        } finally {
            if (bitmap != null) bitmap.recycle();
        }
    }

    @Override
    public void finish() {
        super.finish();
        PiuLinkTransitions.applyModalExit(this);
    }
}
