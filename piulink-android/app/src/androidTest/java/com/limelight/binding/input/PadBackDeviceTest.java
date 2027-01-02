package com.limelight.binding.input;

import android.view.*;
import org.junit.Test;
import static org.junit.Assert.*;

public class PadBackDeviceTest {
    @Test public void onlyAndroid11VirtualPadBackBypassesNavigation() {
        for (int source : new int[]{InputDevice.SOURCE_GAMEPAD, InputDevice.SOURCE_JOYSTICK,
                InputDevice.SOURCE_KEYBOARD, InputDevice.SOURCE_DPAD}) {
            KeyEvent back = new KeyEvent(1, 2, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK,
                    0, 0, -1, 0, 0, source);
            assertEquals(source == InputDevice.SOURCE_GAMEPAD || source == InputDevice.SOURCE_JOYSTICK,
                    ControllerHandler.isVirtualPadBack(30, back, true));
            assertFalse(ControllerHandler.isVirtualPadBack(31, back, true));
            assertFalse(ControllerHandler.isVirtualPadBack(30, back, false));
        }
    }
}
