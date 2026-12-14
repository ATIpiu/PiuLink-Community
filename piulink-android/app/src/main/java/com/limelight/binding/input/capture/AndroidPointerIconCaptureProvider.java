package com.limelight.binding.input.capture;

import android.annotation.TargetApi;
import android.app.Activity;
import android.content.Context;
import android.os.Build;
import android.view.PointerIcon;
import android.view.View;

@TargetApi(Build.VERSION_CODES.N)
public class AndroidPointerIconCaptureProvider extends InputCaptureProvider {
    private final View targetView;
    private final Context context;

    public AndroidPointerIconCaptureProvider(Activity activity, View targetView) {
        this.context = activity;
        this.targetView = targetView;
    }

    public static boolean isCaptureProviderSupported() {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.N;
    }

    private int currentShape = 0;

    @Override
    public void hideCursor() {
        super.hideCursor();
        targetView.setPointerIcon(PointerIcon.getSystemIcon(context, PointerIcon.TYPE_NULL));
    }

    @Override
    public void showCursor() {
        super.showCursor();
        applyPointerIcon(currentShape);
    }

    @Override
    public void setCursorShape(int shape) {
        if (shape < 0) shape = 0;
        currentShape = shape;
        if (isCursorVisible) {
            applyPointerIcon(shape);
        }
    }

    private void applyPointerIcon(int shape) {
        int iconType;
        switch (shape) {
            case 1:  iconType = PointerIcon.TYPE_TEXT; break;
            case 2:  iconType = PointerIcon.TYPE_HAND; break;
            case 3:  iconType = PointerIcon.TYPE_VERTICAL_DOUBLE_ARROW; break;
            case 4:  iconType = PointerIcon.TYPE_HORIZONTAL_DOUBLE_ARROW; break;
            case 5:  iconType = PointerIcon.TYPE_TOP_LEFT_DIAGONAL_DOUBLE_ARROW; break;
            case 6:  iconType = PointerIcon.TYPE_TOP_RIGHT_DIAGONAL_DOUBLE_ARROW; break;
            case 7:  iconType = PointerIcon.TYPE_ALL_SCROLL; break;
            case 8:
            case 9:  iconType = PointerIcon.TYPE_WAIT; break;
            case 10: iconType = PointerIcon.TYPE_CROSSHAIR; break;
            case 11: iconType = PointerIcon.TYPE_NO_DROP; break;
            case 12: iconType = PointerIcon.TYPE_HELP; break;
            case 13: iconType = PointerIcon.TYPE_NULL; break;
            case 0:
            default:
                targetView.setPointerIcon(null);
                return;
        }
        targetView.setPointerIcon(PointerIcon.getSystemIcon(context, iconType));
    }
}
