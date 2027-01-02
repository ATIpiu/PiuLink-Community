package com.limelight.piulink.virtualkeys;

import com.limelight.nvstream.input.KeyboardPacket;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

/**
 * Reference-counted dispatcher that translates virtual key & mouse controls into Moonlight
 * keyboard/mouse packets with proper 0x8000 VK prefixing, modifier tracking, and guaranteed cleanup.
 */
public final class VirtualKeyInputDispatcher {
    public interface Sink {
        void sendKeyboard(short keyWithPrefix, byte direction, byte modifiers);
        void sendMouseButton(byte button, boolean down);
        void sendMouseScroll(byte clicks);
        void sendMouseMove(int deltaX, int deltaY);
        default void sendCameraMove(int dx, int dy) { sendMouseMove(dx, dy); }
    }

    private final Sink sink;
    private final Map<Integer, Integer> keyHolds = new HashMap<>();
    private final Map<Byte, Integer> mouseHolds = new HashMap<>();

    public VirtualKeyInputDispatcher(Sink sink) {
        this.sink = sink;
    }

    public static boolean isRedundantComboPrimaryKey(int vk, byte modifiers) {
        if (modifiers == 0) return false;
        int normalizedVk = vk & 0xFF;
        if ((modifiers & KeyboardPacket.MODIFIER_CTRL) != 0
                && (normalizedVk == 0xA2 || normalizedVk == 0xA3 || normalizedVk == 0x11)) {
            return true;
        }
        if ((modifiers & KeyboardPacket.MODIFIER_ALT) != 0
                && (normalizedVk == 0xA4 || normalizedVk == 0xA5 || normalizedVk == 0x12)) {
            return true;
        }
        if ((modifiers & KeyboardPacket.MODIFIER_SHIFT) != 0
                && (normalizedVk == 0xA0 || normalizedVk == 0xA1 || normalizedVk == 0x10)) {
            return true;
        }
        return (modifiers & KeyboardPacket.MODIFIER_META) != 0
                && (normalizedVk == 0x5B || normalizedVk == 0x5C);
    }

    public synchronized void setKeyComboPressed(int vk, byte modifiers, boolean down) {
        int normalizedVk = vk & 0xFF;
        if (modifiers == 0) {
            setKeyPressed(normalizedVk, down);
            return;
        }
        int[] modVks = {
                (modifiers & KeyboardPacket.MODIFIER_CTRL) != 0 ? 0xA2 : 0,
                (modifiers & KeyboardPacket.MODIFIER_ALT) != 0 ? 0xA4 : 0,
                (modifiers & KeyboardPacket.MODIFIER_SHIFT) != 0 ? 0xA0 : 0,
                (modifiers & KeyboardPacket.MODIFIER_META) != 0 ? 0x5B : 0
        };
        if (down) {
            for (int modVk : modVks) {
                if (modVk != 0 && modVk != normalizedVk) setKeyPressed(modVk, true);
            }
            setKeyPressed(normalizedVk, true);
        } else {
            setKeyPressed(normalizedVk, false);
            for (int i = modVks.length - 1; i >= 0; i--) {
                if (modVks[i] != 0 && modVks[i] != normalizedVk) setKeyPressed(modVks[i], false);
            }
        }
    }

    public synchronized void setKeyPressed(int vk, boolean down) {
        int normalizedVk = vk & 0xFF;
        if (normalizedVk == 0) {
            return;
        }
        int current = keyHolds.getOrDefault(normalizedVk, 0);
        if (down) {
            keyHolds.put(normalizedVk, current + 1);
            if (current == 0 && sink != null) {
                sink.sendKeyboard(withPrefix(normalizedVk), KeyboardPacket.KEY_DOWN, currentModifiers());
            }
        } else {
            if (current <= 0) {
                return;
            }
            if (current == 1) {
                keyHolds.remove(normalizedVk);
                if (sink != null) {
                    sink.sendKeyboard(withPrefix(normalizedVk), KeyboardPacket.KEY_UP, currentModifiers());
                }
            } else {
                keyHolds.put(normalizedVk, current - 1);
            }
        }
    }

    public synchronized void setMouseButtonPressed(byte button, boolean down) {
        if (button == 0) {
            return;
        }
        int current = mouseHolds.getOrDefault(button, 0);
        if (down) {
            mouseHolds.put(button, current + 1);
            if (current == 0 && sink != null) {
                sink.sendMouseButton(button, true);
            }
        } else {
            if (current <= 0) {
                return;
            }
            if (current == 1) {
                mouseHolds.remove(button);
                if (sink != null) {
                    sink.sendMouseButton(button, false);
                }
            } else {
                mouseHolds.put(button, current - 1);
            }
        }
    }

    public void sendMouseScroll(byte clicks) {
        if (clicks != 0 && sink != null) {
            sink.sendMouseScroll(clicks);
        }
    }

    public void sendCameraMove(int dx, int dy) {
        if (sink != null && (dx != 0 || dy != 0)) sink.sendCameraMove(dx, dy);
    }

    public void sendMouseMove(int deltaX, int deltaY) {
        if ((deltaX != 0 || deltaY != 0) && sink != null) {
            sink.sendMouseMove(deltaX, deltaY);
        }
    }

    public synchronized void releaseAll() {
        if (sink != null) {
            // Release non-modifier keys first while preserving remaining modifier bits,
            // then release modifier keys so the host never observes orphaned combos.
            List<Integer> heldNonModifiers = new ArrayList<>();
            List<Integer> heldModifiers = new ArrayList<>();
            for (int vk : keyHolds.keySet()) {
                if (isModifierVk(vk)) {
                    heldModifiers.add(vk);
                } else {
                    heldNonModifiers.add(vk);
                }
            }
            for (int vk : heldNonModifiers) {
                keyHolds.remove(vk);
                sink.sendKeyboard(withPrefix(vk), KeyboardPacket.KEY_UP, currentModifiers());
            }
            for (int vk : heldModifiers) {
                keyHolds.remove(vk);
                sink.sendKeyboard(withPrefix(vk), KeyboardPacket.KEY_UP, currentModifiers());
            }
            keyHolds.clear();

            List<Byte> heldMouse = new ArrayList<>(mouseHolds.keySet());
            mouseHolds.clear();
            for (byte button : heldMouse) {
                sink.sendMouseButton(button, false);
            }
        } else {
            keyHolds.clear();
            mouseHolds.clear();
        }
    }

    private static boolean isModifierVk(int vk) {
        int normalized = vk & 0xFF;
        return normalized == 0x10 || normalized == 0xA0 || normalized == 0xA1
                || normalized == 0x11 || normalized == 0xA2 || normalized == 0xA3
                || normalized == 0x12 || normalized == 0xA4 || normalized == 0xA5
                || normalized == 0x5B || normalized == 0x5C;
    }

    public synchronized boolean isKeyHeld(int vk) {
        return keyHolds.getOrDefault(vk & 0xFF, 0) > 0;
    }

    public synchronized boolean isMouseButtonHeld(byte button) {
        return mouseHolds.getOrDefault(button, 0) > 0;
    }

    public static short withPrefix(int vk) {
        return (short) (0x8000 | (vk & 0xFF));
    }

    private byte currentModifiers() {
        byte mods = 0;
        if (hasAnyKey(0x10, 0xA0, 0xA1)) mods |= KeyboardPacket.MODIFIER_SHIFT;
        if (hasAnyKey(0x11, 0xA2, 0xA3)) mods |= KeyboardPacket.MODIFIER_CTRL;
        if (hasAnyKey(0x12, 0xA4, 0xA5)) mods |= KeyboardPacket.MODIFIER_ALT;
        if (hasAnyKey(0x5B, 0x5C, -1)) mods |= KeyboardPacket.MODIFIER_META;
        return mods;
    }

    private boolean hasAnyKey(int vk1, int vk2, int vk3) {
        return keyHolds.getOrDefault(vk1, 0) > 0
                || keyHolds.getOrDefault(vk2, 0) > 0
                || (vk3 >= 0 && keyHolds.getOrDefault(vk3, 0) > 0);
    }
}
