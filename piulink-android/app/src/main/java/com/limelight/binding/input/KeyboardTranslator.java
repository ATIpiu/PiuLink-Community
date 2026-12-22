package com.limelight.binding.input;

import android.annotation.TargetApi;
import android.hardware.input.InputManager;
import android.os.Build;
import android.util.SparseArray;
import android.view.InputDevice;
import android.view.KeyEvent;

import java.util.Arrays;

/**
 * Class to translate a Android key code into the codes GFE is expecting
 * @author Diego Waxemberg
 * @author Cameron Gutman
 */
public class KeyboardTranslator implements InputManager.InputDeviceListener {
    
    /**
     * GFE's prefix for every key code
     */
    private static final short KEY_PREFIX = (short) 0x80;
    
    public static final int VK_0 = 48;
    public static final int VK_9 = 57;
    public static final int VK_A = 65;
    public static final int VK_Z = 90;
    public static final int VK_NUMPAD0 = 96;
    public static final int VK_BACK_SLASH = 92;
    public static final int VK_CAPS_LOCK = 20;
    public static final int VK_CLEAR = 12;
    public static final int VK_COMMA = 44;
    public static final int VK_BACK_SPACE = 8;
    public static final int VK_EQUALS = 61;
    public static final int VK_ESCAPE = 27;
    public static final int VK_F1 = 112;
    public static final int VK_END = 35;
    public static final int VK_HOME = 36;
    public static final int VK_NUM_LOCK = 144;
    public static final int VK_PAGE_UP = 33;
    public static final int VK_PAGE_DOWN = 34;
    public static final int VK_PLUS = 521;
    public static final int VK_CLOSE_BRACKET = 93;
    public static final int VK_SCROLL_LOCK = 145;
    public static final int VK_SEMICOLON = 59;
    public static final int VK_SLASH = 47;
    public static final int VK_SPACE = 32;
    public static final int VK_PRINTSCREEN = 0x2c;
    public static final int VK_TAB = 9;
    public static final int VK_LEFT = 37;
    public static final int VK_RIGHT = 39;
    public static final int VK_UP = 38;
    public static final int VK_DOWN = 40;
    public static final int VK_BACK_QUOTE = 192;
    public static final int VK_QUOTE = 222;
    public static final int VK_PAUSE = 19;

    private static class KeyboardMapping {
        private final InputDevice device;
        private final int[] deviceKeyCodeToQwertyKeyCode;

        @TargetApi(33)
        public KeyboardMapping(InputDevice device) {
            int maxKeyCode = KeyEvent.getMaxKeyCode();

            this.device = device;
            this.deviceKeyCodeToQwertyKeyCode = new int[maxKeyCode + 1];

            // Any unmatched keycodes are treated as unknown
            Arrays.fill(deviceKeyCodeToQwertyKeyCode, KeyEvent.KEYCODE_UNKNOWN);

            for (int i = 0; i <= maxKeyCode; i++) {
                int deviceKeyCode = device.getKeyCodeForKeyLocation(i);
                if (deviceKeyCode != KeyEvent.KEYCODE_UNKNOWN) {
                    deviceKeyCodeToQwertyKeyCode[deviceKeyCode] = i;
                }
            }
        }

        public int getQwertyKeyCodeForDeviceKeyCode(int deviceKeyCode) {
            if (deviceKeyCode > KeyEvent.getMaxKeyCode()) {
                return KeyEvent.KEYCODE_UNKNOWN;
            }

            return deviceKeyCodeToQwertyKeyCode[deviceKeyCode];
        }
    }

    private final SparseArray<KeyboardMapping> keyboardMappings = new SparseArray<>();

    public KeyboardTranslator() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            for (int deviceId : InputDevice.getDeviceIds()) {
                InputDevice device = InputDevice.getDevice(deviceId);
                if (device != null && device.getKeyboardType() == InputDevice.KEYBOARD_TYPE_ALPHABETIC) {
                    keyboardMappings.set(deviceId, new KeyboardMapping(device));
                }
            }
        }
    }

    public boolean hasNormalizedMapping(int keycode, int deviceId) {
        if (deviceId >= 0) {
            KeyboardMapping mapping = keyboardMappings.get(deviceId);
            if (mapping != null) {
                // Try to map this device-specific keycode onto a QWERTY layout.
                // GFE assumes incoming keycodes are from a QWERTY keyboard.
                int qwertyKeyCode = mapping.getQwertyKeyCodeForDeviceKeyCode(keycode);
                if (qwertyKeyCode != KeyEvent.KEYCODE_UNKNOWN) {
                    return true;
                }
            }
        }

        return false;
    }

    /**
     * Translates the given keycode and returns the GFE keycode
     * @param keycode the code to be translated
     * @param deviceId InputDevice.getId() or -1 if unknown
     * @return a GFE keycode for the given keycode
     */
    public short translate(int keycode, int deviceId) {
        // If a device ID was provided, look up the keyboard mapping
        if (deviceId >= 0) {
            KeyboardMapping mapping = keyboardMappings.get(deviceId);
            if (mapping != null) {
                // Try to map this device-specific keycode onto a QWERTY layout.
                // GFE assumes incoming keycodes are from a QWERTY keyboard.
                int qwertyKeyCode = mapping.getQwertyKeyCodeForDeviceKeyCode(keycode);
                if (qwertyKeyCode != KeyEvent.KEYCODE_UNKNOWN) {
                    keycode = qwertyKeyCode;
                }
            }
        }
        
        return translateKeyCode(keycode);
    }

    public static short translateKeyCode(int keycode) {
        return com.limelight.piulink.PiuLinkRustBridge.nativeTranslateKeyCode(keycode);
    }

    @Override
    public void onInputDeviceAdded(int index) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            InputDevice device = InputDevice.getDevice(index);
            if (device != null && device.getKeyboardType() == InputDevice.KEYBOARD_TYPE_ALPHABETIC) {
                keyboardMappings.put(index, new KeyboardMapping(device));
            }
        }
    }

    @Override
    public void onInputDeviceRemoved(int index) {
        keyboardMappings.remove(index);
    }

    @Override
    public void onInputDeviceChanged(int index) {
        keyboardMappings.remove(index);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            InputDevice device = InputDevice.getDevice(index);
            if (device != null && device.getKeyboardType() == InputDevice.KEYBOARD_TYPE_ALPHABETIC) {
                keyboardMappings.set(index, new KeyboardMapping(device));
            }
        }
    }
}
