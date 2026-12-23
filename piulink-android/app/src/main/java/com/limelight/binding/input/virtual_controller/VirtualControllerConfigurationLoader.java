/**
 * Created by Karim Mreisi.
 */

package com.limelight.binding.input.virtual_controller;

import android.app.Activity;
import android.content.Context;
import android.content.SharedPreferences;
import android.widget.FrameLayout;

import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.preferences.PreferenceConfiguration;

import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;

public class VirtualControllerConfigurationLoader {
    public static final String OSC_PREFERENCE = "OSC";
    private static final String KEY_LAYOUT_PRESET = "layout_preset";

    private static int getPercent(
            int percent,
            int total) {
        return (int) (((float) total / (float) 100) * (float) percent);
    }

    // The default controls are specified using a grid of 128*72 cells at 16:9
    private static int screenScale(int units, int height) {
        return (int) (((float) height / (float) 72) * (float) units);
    }

    private static DigitalPad createDigitalPad(
            final VirtualController controller,
            final Context context) {

        DigitalPad digitalPad = new DigitalPad(controller, context);
        digitalPad.addDigitalPadListener(new DigitalPad.DigitalPadListener() {
            @Override
            public void onDirectionChange(int direction) {
                VirtualController.ControllerInputContext inputContext =
                        controller.getControllerInputContext();

                if ((direction & DigitalPad.DIGITAL_PAD_DIRECTION_LEFT) != 0) {
                    inputContext.inputMap |= ControllerPacket.LEFT_FLAG;
                }
                else {
                    inputContext.inputMap &= ~ControllerPacket.LEFT_FLAG;
                }
                if ((direction & DigitalPad.DIGITAL_PAD_DIRECTION_RIGHT) != 0) {
                    inputContext.inputMap |= ControllerPacket.RIGHT_FLAG;
                }
                else {
                    inputContext.inputMap &= ~ControllerPacket.RIGHT_FLAG;
                }
                if ((direction & DigitalPad.DIGITAL_PAD_DIRECTION_UP) != 0) {
                    inputContext.inputMap |= ControllerPacket.UP_FLAG;
                }
                else {
                    inputContext.inputMap &= ~ControllerPacket.UP_FLAG;
                }
                if ((direction & DigitalPad.DIGITAL_PAD_DIRECTION_DOWN) != 0) {
                    inputContext.inputMap |= ControllerPacket.DOWN_FLAG;
                }
                else {
                    inputContext.inputMap &= ~ControllerPacket.DOWN_FLAG;
                }

                controller.sendControllerInputContext();
            }
        });

        return digitalPad;
    }

    private static DigitalButton createDigitalButton(
            final int elementId,
            final int keyShort,
            final int keyLong,
            final int layer,
            final String text,
            final int icon,
            final VirtualController controller,
            final Context context) {
        DigitalButton button = new DigitalButton(controller, elementId, layer, context);
        button.setText(text);
        button.setIcon(icon);

        button.addDigitalButtonListener(new DigitalButton.DigitalButtonListener() {
            @Override
            public void onClick() {
                VirtualController.ControllerInputContext inputContext =
                        controller.getControllerInputContext();
                inputContext.inputMap |= keyShort;

                controller.sendControllerInputContext();
            }

            @Override
            public void onLongClick() {
                VirtualController.ControllerInputContext inputContext =
                        controller.getControllerInputContext();
                inputContext.inputMap |= keyLong;

                controller.sendControllerInputContext();
            }

            @Override
            public void onRelease() {
                VirtualController.ControllerInputContext inputContext =
                        controller.getControllerInputContext();
                inputContext.inputMap &= ~keyShort;
                inputContext.inputMap &= ~keyLong;

                controller.sendControllerInputContext();
            }
        });

        return button;
    }

    private static DigitalButton createLeftTrigger(
            final int layer,
            final String text,
            final int icon,
            final VirtualController controller,
            final Context context) {
        LeftTrigger button = new LeftTrigger(controller, layer, context);
        button.setText(text);
        button.setIcon(icon);
        return button;
    }

    private static DigitalButton createRightTrigger(
            final int layer,
            final String text,
            final int icon,
            final VirtualController controller,
            final Context context) {
        RightTrigger button = new RightTrigger(controller, layer, context);
        button.setText(text);
        button.setIcon(icon);
        return button;
    }

    private static AnalogStick createLeftStick(
            final VirtualController controller,
            final Context context) {
        return new LeftAnalogStick(controller, context);
    }

    private static AnalogStick createRightStick(
            final VirtualController controller,
            final Context context) {
        return new RightAnalogStick(controller, context);
    }


    private static final int TRIGGER_L_BASE_X = 1;
    private static final int TRIGGER_R_BASE_X = 92;
    private static final int TRIGGER_DISTANCE = 23;
    private static final int TRIGGER_BASE_Y = 31;
    private static final int TRIGGER_WIDTH = 12;
    private static final int TRIGGER_HEIGHT = 9;

    // Face buttons are defined based on the Y button (button number 9)
    private static final int BUTTON_BASE_X = 106;
    private static final int BUTTON_BASE_Y = 1;
    private static final int BUTTON_SIZE = 10;

    private static final int DPAD_BASE_X = 4;
    private static final int DPAD_BASE_Y = 41;
    private static final int DPAD_SIZE = 30;

    private static final int ANALOG_L_BASE_X = 6;
    private static final int ANALOG_L_BASE_Y = 4;
    private static final int ANALOG_R_BASE_X = 98;
    private static final int ANALOG_R_BASE_Y = 42;
    private static final int ANALOG_SIZE = 26;

    private static final int L3_R3_BASE_Y = 60;

    private static final int START_X = 83;
    private static final int BACK_X = 34;
    private static final int START_BACK_Y = 64;
    private static final int START_BACK_WIDTH = 12;
    private static final int START_BACK_HEIGHT = 7;

    // Make the Guide Menu be in the center of START and BACK menu
    private static final int GUIDE_X = (START_X + BACK_X) / 2;
    private static final int GUIDE_Y = START_BACK_Y;

    public static void createDefaultLayout(final VirtualController controller, final Context context) {

        PreferenceConfiguration config = PreferenceConfiguration.readPreferences(context);

        int containerWidth = controller.getContainerWidth();
        int containerHeight = controller.getContainerHeight();
        int safeLeft = controller.getSafeInsetLeft();
        int safeRight = controller.getSafeInsetRight();
        int bottomClearance = controller.getEffectiveBottomClearance();

        int usableWidth = Math.max(1, containerWidth - safeLeft - safeRight);
        int usableHeight = Math.max(1, containerHeight - bottomClearance);

        // Scale the 128x72 (16:9) grid to fit within usableWidth x usableHeight without pulling
        // right-side controls over left-side controls on portrait, 4:3, 3:2, or tablet screens.
        int height = Math.max(1, Math.min(usableHeight, usableWidth * 9 / 16));
        int rightDisplacement = Math.max(0, usableWidth - height * 16 / 9);
        int verticalOffset = Math.max(0, usableHeight - height);

        // NOTE: Some of these getPercent() expressions seem like they can be combined
        // into a single call. Due to floating point rounding, this isn't actually possible.

        if (!config.onlyL3R3)
        {
            controller.addElement(createDigitalPad(controller, context),
                    safeLeft + screenScale(DPAD_BASE_X, height),
                    verticalOffset + screenScale(DPAD_BASE_Y, height),
                    screenScale(DPAD_SIZE, height),
                    screenScale(DPAD_SIZE, height)
            );

            controller.addElement(createDigitalButton(
                    VirtualControllerElement.EID_A,
                    !config.flipFaceButtons ? ControllerPacket.A_FLAG : ControllerPacket.B_FLAG, 0, 1,
                    !config.flipFaceButtons ? "A" : "B", -1, controller, context),
                    safeLeft + screenScale(BUTTON_BASE_X, height) + rightDisplacement,
                    verticalOffset + screenScale(BUTTON_BASE_Y + 2 * BUTTON_SIZE, height),
                    screenScale(BUTTON_SIZE, height),
                    screenScale(BUTTON_SIZE, height)
            );

            controller.addElement(createDigitalButton(
                    VirtualControllerElement.EID_B,
                    config.flipFaceButtons ? ControllerPacket.A_FLAG : ControllerPacket.B_FLAG, 0, 1,
                    config.flipFaceButtons ? "A" : "B", -1, controller, context),
                    safeLeft + screenScale(BUTTON_BASE_X + BUTTON_SIZE, height) + rightDisplacement,
                    verticalOffset + screenScale(BUTTON_BASE_Y + BUTTON_SIZE, height),
                    screenScale(BUTTON_SIZE, height),
                    screenScale(BUTTON_SIZE, height)
            );

            controller.addElement(createDigitalButton(
                    VirtualControllerElement.EID_X,
                    !config.flipFaceButtons ? ControllerPacket.X_FLAG : ControllerPacket.Y_FLAG, 0, 1,
                    !config.flipFaceButtons ? "X" : "Y", -1, controller, context),
                    safeLeft + screenScale(BUTTON_BASE_X - BUTTON_SIZE, height) + rightDisplacement,
                    verticalOffset + screenScale(BUTTON_BASE_Y + BUTTON_SIZE, height),
                    screenScale(BUTTON_SIZE, height),
                    screenScale(BUTTON_SIZE, height)
            );

            controller.addElement(createDigitalButton(
                    VirtualControllerElement.EID_Y,
                    config.flipFaceButtons ? ControllerPacket.X_FLAG : ControllerPacket.Y_FLAG, 0, 1,
                    config.flipFaceButtons ? "X" : "Y", -1, controller, context),
                    safeLeft + screenScale(BUTTON_BASE_X, height) + rightDisplacement,
                    verticalOffset + screenScale(BUTTON_BASE_Y, height),
                    screenScale(BUTTON_SIZE, height),
                    screenScale(BUTTON_SIZE, height)
            );

            controller.addElement(createLeftTrigger(
                    1, "LT", -1, controller, context),
                    safeLeft + screenScale(TRIGGER_L_BASE_X, height),
                    verticalOffset + screenScale(TRIGGER_BASE_Y, height),
                    screenScale(TRIGGER_WIDTH, height),
                    screenScale(TRIGGER_HEIGHT, height)
            );

            controller.addElement(createRightTrigger(
                    1, "RT", -1, controller, context),
                    safeLeft + screenScale(TRIGGER_R_BASE_X + TRIGGER_DISTANCE, height) + rightDisplacement,
                    verticalOffset + screenScale(TRIGGER_BASE_Y, height),
                    screenScale(TRIGGER_WIDTH, height),
                    screenScale(TRIGGER_HEIGHT, height)
            );

            controller.addElement(createDigitalButton(
                    VirtualControllerElement.EID_LB,
                    ControllerPacket.LB_FLAG, 0, 1, "LB", -1, controller, context),
                    safeLeft + screenScale(TRIGGER_L_BASE_X + TRIGGER_DISTANCE, height),
                    verticalOffset + screenScale(TRIGGER_BASE_Y, height),
                    screenScale(TRIGGER_WIDTH, height),
                    screenScale(TRIGGER_HEIGHT, height)
            );

            controller.addElement(createDigitalButton(
                    VirtualControllerElement.EID_RB,
                    ControllerPacket.RB_FLAG, 0, 1, "RB", -1, controller, context),
                    safeLeft + screenScale(TRIGGER_R_BASE_X, height) + rightDisplacement,
                    verticalOffset + screenScale(TRIGGER_BASE_Y, height),
                    screenScale(TRIGGER_WIDTH, height),
                    screenScale(TRIGGER_HEIGHT, height)
            );

            controller.addElement(createLeftStick(controller, context),
                    safeLeft + screenScale(ANALOG_L_BASE_X, height),
                    verticalOffset + screenScale(ANALOG_L_BASE_Y, height),
                    screenScale(ANALOG_SIZE, height),
                    screenScale(ANALOG_SIZE, height)
            );

            controller.addElement(createRightStick(controller, context),
                    safeLeft + screenScale(ANALOG_R_BASE_X, height) + rightDisplacement,
                    verticalOffset + screenScale(ANALOG_R_BASE_Y, height),
                    screenScale(ANALOG_SIZE, height),
                    screenScale(ANALOG_SIZE, height)
            );

            controller.addElement(createDigitalButton(
                    VirtualControllerElement.EID_BACK,
                    ControllerPacket.BACK_FLAG, 0, 2, "BACK", -1, controller, context),
                    safeLeft + screenScale(BACK_X, height),
                    verticalOffset + screenScale(START_BACK_Y, height),
                    screenScale(START_BACK_WIDTH, height),
                    screenScale(START_BACK_HEIGHT, height)
            );

            controller.addElement(createDigitalButton(
                    VirtualControllerElement.EID_START,
                    ControllerPacket.PLAY_FLAG, 0, 3, "START", -1, controller, context),
                    safeLeft + screenScale(START_X, height) + rightDisplacement,
                    verticalOffset + screenScale(START_BACK_Y, height),
                    screenScale(START_BACK_WIDTH, height),
                    screenScale(START_BACK_HEIGHT, height)
            );
        }
        else {
            controller.addElement(createDigitalButton(
                    VirtualControllerElement.EID_LSB,
                    ControllerPacket.LS_CLK_FLAG, 0, 1, "L3", -1, controller, context),
                    safeLeft + screenScale(TRIGGER_L_BASE_X, height),
                    verticalOffset + screenScale(L3_R3_BASE_Y, height),
                    screenScale(TRIGGER_WIDTH, height),
                    screenScale(TRIGGER_HEIGHT, height)
            );

            controller.addElement(createDigitalButton(
                    VirtualControllerElement.EID_RSB,
                    ControllerPacket.RS_CLK_FLAG, 0, 1, "R3", -1, controller, context),
                    safeLeft + screenScale(TRIGGER_R_BASE_X + TRIGGER_DISTANCE, height) + rightDisplacement,
                    verticalOffset + screenScale(L3_R3_BASE_Y, height),
                    screenScale(TRIGGER_WIDTH, height),
                    screenScale(TRIGGER_HEIGHT, height)
            );
        }

        if(config.showGuideButton){
            controller.addElement(createDigitalButton(VirtualControllerElement.EID_GDB,
                            ControllerPacket.SPECIAL_BUTTON_FLAG, 0, 1, "GUIDE", -1, controller, context),
                    safeLeft + screenScale(GUIDE_X, height) + rightDisplacement / 2,
                    verticalOffset + screenScale(GUIDE_Y, height),
                    screenScale(START_BACK_WIDTH, height),
                    screenScale(START_BACK_HEIGHT, height)
            );
        }

        controller.setOpacity(config.oscOpacity);
    }

    public static void resetProfile(final Context context) {
        context.getSharedPreferences(OSC_PREFERENCE, Activity.MODE_PRIVATE).edit().clear().apply();
    }

    public static int getLayoutPreset(final Context context) {
        SharedPreferences preferences = context.getSharedPreferences(OSC_PREFERENCE, Activity.MODE_PRIVATE);
        if (!preferences.contains(KEY_LAYOUT_PRESET)) {
            return hasSavedElementConfiguration(preferences)
                    ? VirtualControllerLayoutPresets.PRESET_CUSTOM
                    : VirtualControllerLayoutPresets.PRESET_STANDARD;
        }
        int preset = preferences.getInt(KEY_LAYOUT_PRESET,
                VirtualControllerLayoutPresets.PRESET_STANDARD);
        if (preset == VirtualControllerLayoutPresets.PRESET_CUSTOM) {
            return VirtualControllerLayoutPresets.PRESET_CUSTOM;
        }
        return VirtualControllerLayoutPresets.normalize(preset);
    }

    private static boolean hasSavedElementConfiguration(SharedPreferences preferences) {
        for (String key : preferences.getAll().keySet()) {
            if (key.isEmpty()) continue;
            boolean numeric = true;
            for (int i = 0; i < key.length(); i++) {
                if (!Character.isDigit(key.charAt(i))) {
                    numeric = false;
                    break;
                }
            }
            if (numeric) return true;
        }
        return false;
    }

    public static String getLayoutPresetName(final Context context) {
        return VirtualControllerLayoutPresets.nameOrCustom(getLayoutPreset(context));
    }

    public static void applyLayoutPreset(final VirtualController controller,
                                         final Context context,
                                         final int presetIndex) {
        int normalized = VirtualControllerLayoutPresets.normalize(presetIndex);
        context.getSharedPreferences(OSC_PREFERENCE, Activity.MODE_PRIVATE).edit()
                .clear()
                .putInt(KEY_LAYOUT_PRESET, normalized)
                .apply();
        controller.refreshLayout();
    }

    public static void saveProfile(final VirtualController controller,
                                   final Context context) {
        SharedPreferences.Editor prefEditor = context.getSharedPreferences(OSC_PREFERENCE, Activity.MODE_PRIVATE).edit();

        for (VirtualControllerElement element : controller.getElements()) {
            String prefKey = ""+element.elementId;
            try {
                prefEditor.putString(prefKey, element.getConfiguration().toString());
            } catch (JSONException e) {
                e.printStackTrace();
            }
        }
        prefEditor.putInt(KEY_LAYOUT_PRESET, VirtualControllerLayoutPresets.PRESET_CUSTOM);

        prefEditor.apply();
    }

    public static void loadFromPreferences(final VirtualController controller, final Context context) {
        SharedPreferences pref = context.getSharedPreferences(OSC_PREFERENCE, Activity.MODE_PRIVATE);

        for (VirtualControllerElement element : controller.getElements()) {
            String prefKey = ""+element.elementId;

            String jsonConfig = pref.getString(prefKey, null);
            if (jsonConfig != null) {
                try {
                    element.loadConfiguration(new JSONObject(jsonConfig));
                } catch (JSONException e) {
                    e.printStackTrace();

                    // Remove the corrupt element from the preferences
                    pref.edit().remove(prefKey).apply();
                }
            }
        }

        applySelectedLayoutPreset(controller, context);
    }

    private static void applySelectedLayoutPreset(final VirtualController controller,
                                                  final Context context) {
        int preset = getLayoutPreset(context);
        if (preset == VirtualControllerLayoutPresets.PRESET_STANDARD
                || preset == VirtualControllerLayoutPresets.PRESET_CUSTOM) {
            return;
        }
        applyLayoutPresetInMemory(controller, preset);
    }

    /**
     * Applies a built-in transform to the controller without touching preferences.
     * Used by preset previews and for capturing built-in layouts.
     */
    public static void applyLayoutPresetInMemory(final VirtualController controller,
                                                 final int presetIndex) {
        int preset = VirtualControllerLayoutPresets.normalize(presetIndex);
        if (preset == VirtualControllerLayoutPresets.PRESET_STANDARD) {
            return;
        }
        List<VirtualControllerElement> elements = controller.getElements();
        List<VirtualControllerLayoutPresets.Box> boxes = new ArrayList<>();
        for (VirtualControllerElement element : elements) {
            FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) element.getLayoutParams();
            boxes.add(new VirtualControllerLayoutPresets.Box(
                    element.elementId, lp.leftMargin, lp.topMargin, lp.width, lp.height));
        }
        int safeLeft = controller.getSafeInsetLeft();
        int usableWidth = Math.max(1, controller.getContainerWidth()
                - safeLeft - controller.getSafeInsetRight());
        int usableHeight = Math.max(1, controller.getContainerHeight()
                - controller.getEffectiveBottomClearance());
        VirtualControllerLayoutPresets.apply(preset, boxes, safeLeft, usableWidth, usableHeight);
        for (int i = 0; i < elements.size(); i++) {
            VirtualControllerElement element = elements.get(i);
            FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) element.getLayoutParams();
            VirtualControllerLayoutPresets.Box box = boxes.get(i);
            lp.leftMargin = box.left;
            lp.topMargin = box.top;
            lp.width = box.width;
            lp.height = box.height;
            lp.rightMargin = 0;
            lp.bottomMargin = 0;
            element.requestLayout();
        }
    }
}
