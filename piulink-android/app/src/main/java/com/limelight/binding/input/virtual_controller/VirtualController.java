/**
 * Created by Karim Mreisi.
 */

package com.limelight.binding.input.virtual_controller;

import android.content.Context;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.view.DisplayCutout;
import android.view.View;
import android.view.WindowInsets;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.Toast;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.input.ControllerHandler;

import java.util.ArrayList;
import java.util.List;

public class VirtualController {
    public interface MouseLookListener {
        void onMouseLookMove(short dx, short dy);
    }

    public interface LayoutSavedListener {
        void onLayoutSaved();
    }

    public static class ControllerInputContext {
        public short inputMap = 0x0000;
        public byte leftTrigger = 0x00;
        public byte rightTrigger = 0x00;
        public short rightStickX = 0x0000;
        public short rightStickY = 0x0000;
        public short leftStickX = 0x0000;
        public short leftStickY = 0x0000;
    }

    public enum ControllerMode {
        Active,
        MoveButtons,
        ResizeButtons
    }

    private static final boolean _PRINT_DEBUG_INFORMATION = false;

    private final ControllerHandler controllerHandler;
    private final Context context;
    private final Handler handler;
    private MouseLookListener mouseLookListener;
    private LayoutSavedListener layoutSavedListener;
    private boolean rightStickMouseLook;

    private final Runnable delayedRetransmitRunnable = new Runnable() {
        @Override
        public void run() {
            sendControllerInputContextInternal();
        }
    };

    private FrameLayout frame_layout = null;
    private int bottomSafeClearancePx = 0;
    private int lastLayoutWidth = -1;
    private int lastLayoutHeight = -1;
    private int lastBottomClearance = -1;
    private boolean hidden = false;
    private final Runnable pendingRefreshRunnable = new Runnable() {
        @Override
        public void run() {
            if (currentMode == ControllerMode.Active && frame_layout != null &&
                    frame_layout.getWidth() > 0 && frame_layout.getHeight() > 0) {
                refreshLayout();
            }
        }
    };

    ControllerMode currentMode = ControllerMode.Active;
    ControllerInputContext inputContext = new ControllerInputContext();

    private Button buttonConfigure = null;

    private List<VirtualControllerElement> elements = new ArrayList<>();

    public VirtualController(final ControllerHandler controllerHandler, FrameLayout layout, final Context context) {
        this.controllerHandler = controllerHandler;
        this.frame_layout = layout;
        this.context = context;
        this.handler = new Handler(Looper.getMainLooper());

        buttonConfigure = new Button(context);
        buttonConfigure.setAlpha(0.35f);
        buttonConfigure.setFocusable(false);
        buttonConfigure.setBackgroundResource(R.drawable.ic_settings);
        buttonConfigure.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                cycleConfigurationMode();
            }
        });

        if (frame_layout != null) {
            frame_layout.addOnLayoutChangeListener(new View.OnLayoutChangeListener() {
                @Override
                public void onLayoutChange(View v, int left, int top, int right, int bottom,
                                           int oldLeft, int oldTop, int oldRight, int oldBottom) {
                    int w = right - left;
                    int h = bottom - top;
                    if (w > 0 && h > 0 && (w != lastLayoutWidth || h != lastLayoutHeight)) {
                        handler.removeCallbacks(pendingRefreshRunnable);
                        handler.post(pendingRefreshRunnable);
                    }
                }
            });
        }
    }

    private int dpToPx(int dp) {
        return Math.round(dp * context.getResources().getDisplayMetrics().density);
    }

    public int getContainerWidth() {
        if (frame_layout != null && frame_layout.getWidth() > 0) {
            return frame_layout.getWidth();
        }
        return context.getResources().getDisplayMetrics().widthPixels;
    }

    public int getContainerHeight() {
        if (frame_layout != null && frame_layout.getHeight() > 0) {
            return frame_layout.getHeight();
        }
        int screenHeight = context.getResources().getDisplayMetrics().heightPixels;
        return Math.max(1, screenHeight - bottomSafeClearancePx);
    }

    public int getEffectiveBottomClearance() {
        int safeBottom = getSafeInsetBottom();
        if (frame_layout != null && frame_layout.getHeight() > 0) {
            // frame_layout (streamVideoStage) sits above bottomShortcutBar, so keep a small
            // breathing clearance when the bar is visible instead of subtracting its full height twice.
            int extra = bottomSafeClearancePx > 0 ? dpToPx(8) : 0;
            return Math.max(safeBottom, extra);
        }
        return Math.max(safeBottom, bottomSafeClearancePx);
    }

    public int getSafeInsetLeft() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P && frame_layout != null) {
            WindowInsets insets = frame_layout.getRootWindowInsets();
            if (insets != null) {
                DisplayCutout cutout = insets.getDisplayCutout();
                if (cutout != null) {
                    return cutout.getSafeInsetLeft();
                }
            }
        }
        return 0;
    }

    public int getSafeInsetRight() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P && frame_layout != null) {
            WindowInsets insets = frame_layout.getRootWindowInsets();
            if (insets != null) {
                DisplayCutout cutout = insets.getDisplayCutout();
                if (cutout != null) {
                    return cutout.getSafeInsetRight();
                }
            }
        }
        return 0;
    }

    public int getSafeInsetTop() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P && frame_layout != null) {
            WindowInsets insets = frame_layout.getRootWindowInsets();
            if (insets != null) {
                DisplayCutout cutout = insets.getDisplayCutout();
                if (cutout != null) {
                    return cutout.getSafeInsetTop();
                }
            }
        }
        return 0;
    }

    public int getSafeInsetBottom() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P && frame_layout != null) {
            WindowInsets insets = frame_layout.getRootWindowInsets();
            if (insets != null) {
                DisplayCutout cutout = insets.getDisplayCutout();
                if (cutout != null) {
                    return cutout.getSafeInsetBottom();
                }
            }
        }
        return 0;
    }

    public void setBottomSafeClearance(int clearancePx) {
        int clamped = Math.max(0, clearancePx);
        if (bottomSafeClearancePx != clamped) {
            bottomSafeClearancePx = clamped;
            if (currentMode == ControllerMode.Active) {
                handler.removeCallbacks(pendingRefreshRunnable);
                handler.post(pendingRefreshRunnable);
            }
        }
    }

    public void setLayoutSavedListener(LayoutSavedListener listener) {
        this.layoutSavedListener = listener;
    }

    private void notifyLayoutSaved() {
        if (layoutSavedListener != null) {
            layoutSavedListener.onLayoutSaved();
        }
    }

    public void cycleConfigurationMode() {
        int messageRes;

        if (currentMode == ControllerMode.Active) {
            resetInputState();
            currentMode = ControllerMode.MoveButtons;
            messageRes = R.string.stream_osc_mode_move;
        } else if (currentMode == ControllerMode.MoveButtons) {
            currentMode = ControllerMode.ResizeButtons;
            messageRes = R.string.stream_osc_mode_resize;
        } else {
            currentMode = ControllerMode.Active;
            VirtualControllerConfigurationLoader.saveProfile(VirtualController.this, context);
            notifyLayoutSaved();
            messageRes = R.string.stream_osc_mode_saved;
        }

        Toast.makeText(context, messageRes, Toast.LENGTH_SHORT).show();

        buttonConfigure.invalidate();

        for (VirtualControllerElement element : elements) {
            element.invalidate();
        }
    }

    public void startEditingLayout() {
        show();
        if (currentMode == ControllerMode.Active) {
            resetInputState();
            currentMode = ControllerMode.MoveButtons;
            Toast.makeText(context, R.string.stream_osc_mode_move, Toast.LENGTH_SHORT).show();
        } else {
            currentMode = ControllerMode.Active;
            VirtualControllerConfigurationLoader.saveProfile(VirtualController.this, context);
            notifyLayoutSaved();
            Toast.makeText(context, R.string.stream_osc_mode_saved, Toast.LENGTH_SHORT).show();
        }
        buttonConfigure.invalidate();
        for (VirtualControllerElement element : elements) {
            element.invalidate();
        }
    }

    public void resetInputState() {
        handler.removeCallbacks(delayedRetransmitRunnable);
        for (VirtualControllerElement element : elements) {
            element.cancelActiveInput();
        }
        handler.removeCallbacks(delayedRetransmitRunnable);
        inputContext.inputMap = 0x0000;
        inputContext.leftTrigger = 0x00;
        inputContext.rightTrigger = 0x00;
        inputContext.leftStickX = 0x0000;
        inputContext.leftStickY = 0x0000;
        inputContext.rightStickX = 0x0000;
        inputContext.rightStickY = 0x0000;
        sendControllerInputContextInternal();
    }

    public void resetLayout() {
        resetInputState();
        VirtualControllerConfigurationLoader.resetProfile(context);
        currentMode = ControllerMode.Active;
        refreshLayout();
        show();
        Toast.makeText(context, R.string.stream_osc_layout_reset, Toast.LENGTH_SHORT).show();
    }

    public void applyLayoutPreset(int presetIndex) {
        currentMode = ControllerMode.Active;
        VirtualControllerConfigurationLoader.applyLayoutPreset(this, context, presetIndex);
        show();
    }

    Handler getHandler() {
        return handler;
    }

    public void exitConfigurationMode() {
        if (currentMode != ControllerMode.Active) {
            currentMode = ControllerMode.Active;
            if (buttonConfigure != null) {
                buttonConfigure.invalidate();
            }
            for (VirtualControllerElement element : elements) {
                element.invalidate();
            }
        }
    }

    public void hide() {
        hidden = true;
        exitConfigurationMode();
        resetInputState();
        for (VirtualControllerElement element : elements) {
            element.setVisibility(View.INVISIBLE);
        }

        buttonConfigure.setVisibility(View.INVISIBLE);
    }

    public void show() {
        hidden = false;
        for (VirtualControllerElement element : elements) {
            element.setVisibility(View.VISIBLE);
        }

        buttonConfigure.setVisibility(View.VISIBLE);
    }

    public void removeElements() {
        resetInputState();
        for (VirtualControllerElement element : elements) {
            frame_layout.removeView(element);
        }
        elements.clear();

        frame_layout.removeView(buttonConfigure);
    }

    public void setOpacity(int opacity) {
        for (VirtualControllerElement element : elements) {
            element.setOpacity(opacity);
        }
    }


    public void addElement(VirtualControllerElement element, int x, int y, int width, int height) {
        elements.add(element);
        int containerWidth = getContainerWidth();
        int containerHeight = getContainerHeight();
        int clampedW = Math.max(20, Math.min(width, containerWidth));
        int clampedH = Math.max(20, Math.min(height, containerHeight));
        int clampedX = Math.max(0, Math.min(x, Math.max(0, containerWidth - clampedW)));
        int clampedY = Math.max(0, Math.min(y, Math.max(0, containerHeight - clampedH)));

        FrameLayout.LayoutParams layoutParams = new FrameLayout.LayoutParams(clampedW, clampedH);
        layoutParams.setMargins(clampedX, clampedY, 0, 0);
        if (hidden) {
            element.setVisibility(View.INVISIBLE);
        }

        frame_layout.addView(element, layoutParams);
    }

    public List<VirtualControllerElement> getElements() {
        return elements;
    }

    private static final void _DBG(String text) {
        if (_PRINT_DEBUG_INFORMATION) {
            LimeLog.info("VirtualController: " + text);
        }
    }

    public void refreshLayout() {
        removeElements();

        int containerWidth = getContainerWidth();
        int containerHeight = getContainerHeight();
        lastLayoutWidth = frame_layout != null && frame_layout.getWidth() > 0 ? frame_layout.getWidth() : -1;
        lastLayoutHeight = frame_layout != null && frame_layout.getHeight() > 0 ? frame_layout.getHeight() : -1;
        lastBottomClearance = bottomSafeClearancePx;

        int safeLeft = getSafeInsetLeft();
        int safeTop = getSafeInsetTop();
        int buttonSize = Math.max(dpToPx(36), (int)(Math.min(containerWidth, containerHeight) * 0.06f));
        FrameLayout.LayoutParams params = new FrameLayout.LayoutParams(buttonSize, buttonSize);
        params.leftMargin = Math.max(0, Math.min(safeLeft + dpToPx(48), Math.max(0, containerWidth - buttonSize)));
        params.topMargin = Math.max(0, Math.min(safeTop + dpToPx(12), Math.max(0, containerHeight - buttonSize)));
        if (hidden) {
            buttonConfigure.setVisibility(View.INVISIBLE);
        } else {
            buttonConfigure.setVisibility(View.VISIBLE);
        }
        frame_layout.addView(buttonConfigure, params);

        // Start with the default layout
        VirtualControllerConfigurationLoader.createDefaultLayout(this, context);

        // Apply user preferences onto the default layout
        VirtualControllerConfigurationLoader.loadFromPreferences(this, context);
    }

    public ControllerMode getControllerMode() {
        return currentMode;
    }

    public ControllerInputContext getControllerInputContext() {
        return inputContext;
    }

    public void setMouseLookListener(MouseLookListener listener) {
        this.mouseLookListener = listener;
    }

    public void setRightStickMouseLook(boolean enabled) {
        this.rightStickMouseLook = enabled;
    }

    public boolean isRightStickMouseLook() {
        return rightStickMouseLook;
    }

    void sendMouseLookMove(short dx, short dy) {
        if (mouseLookListener != null && (dx != 0 || dy != 0)) {
            mouseLookListener.onMouseLookMove(dx, dy);
        }
    }

    private void sendControllerInputContextInternal() {
        _DBG("INPUT_MAP + " + inputContext.inputMap);
        _DBG("LEFT_TRIGGER " + inputContext.leftTrigger);
        _DBG("RIGHT_TRIGGER " + inputContext.rightTrigger);
        _DBG("LEFT STICK X: " + inputContext.leftStickX + " Y: " + inputContext.leftStickY);
        _DBG("RIGHT STICK X: " + inputContext.rightStickX + " Y: " + inputContext.rightStickY);

        if (controllerHandler != null) {
            controllerHandler.reportOscState(
                    inputContext.inputMap,
                    inputContext.leftStickX,
                    inputContext.leftStickY,
                    inputContext.rightStickX,
                    inputContext.rightStickY,
                    inputContext.leftTrigger,
                    inputContext.rightTrigger
            );
        }
    }

    void sendControllerInputContext() {
        // Cancel retransmissions of prior gamepad inputs
        handler.removeCallbacks(delayedRetransmitRunnable);

        sendControllerInputContextInternal();

        // HACK: GFE sometimes discards gamepad packets when they are received
        // very shortly after another. This can be critical if an axis zeroing packet
        // is lost and causes an analog stick to get stuck. To avoid this, we retransmit
        // the gamepad state a few times unless another input event happens before then.
        handler.postDelayed(delayedRetransmitRunnable, 25);
        handler.postDelayed(delayedRetransmitRunnable, 50);
        handler.postDelayed(delayedRetransmitRunnable, 75);
    }
}
