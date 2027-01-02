package com.limelight;

import android.app.Activity;
import android.content.*;
import android.os.*;
import android.view.*;
import android.widget.*;
import androidx.test.platform.app.InstrumentationRegistry;
import com.limelight.piulink.*;
import com.limelight.binding.video.PerformanceOverlayData;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.ui.PerformanceOverlayView;
import com.limelight.piulink.virtualkeys.VirtualKeyOverlayController;
import com.limelight.preferences.AddComputerManually;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.StreamView;
import java.lang.reflect.*;
import java.util.concurrent.FutureTask;
import org.junit.Test;
import static org.junit.Assert.*;

/** Exercise real Game handlers in a test-only view hierarchy, without opening a Host session. */
public class StreamControlsDeviceTest {
    private static final class Controls extends Game {
        final Activity host;
        int backs, toggles;
        LinearLayout dock;
        Controls(Activity host) {
            this.host = host;
            attachBaseContext(host);
            layoutPrefs = host.getSharedPreferences("test_controls", MODE_PRIVATE);
            prefConfig = new PreferenceConfiguration();
        }
        @Override public SharedPreferences getSharedPreferences(String name, int mode) {
            return super.getSharedPreferences("test_stream_controls_" + name, mode);
        }
        @Override public Window getWindow() { return host.getWindow(); }
        @Override public <T extends View> T findViewById(int id) {
            return id == R.id.streamQuickDock ? (T) dock : null;
        }
        @Override boolean usesBottomShortcuts() { return true; }
        @Override public void onBackPressed() { backs++; }
        @Override void setStreamMenuOpen(boolean open, boolean animate) { toggles++; streamMenuOpen = open; }
        void put(String key, Object value) throws Exception {
            Field f = Game.class.getDeclaredField(key);
            f.setAccessible(true);
            f.set(this, value);
        }
        Object get(String key) throws Exception { return read(this, Game.class, key); }
        void call(String name) throws Exception {
            Method method = Game.class.getDeclaredMethod(name);
            method.setAccessible(true);
            method.invoke(this);
        }
    }
    private static Object read(Object obj, Class<?> cls, String key) throws Exception {
        Field f = cls.getDeclaredField(key);
        f.setAccessible(true);
        return f.get(obj);
    }

    interface Check { void run(Controls game) throws Exception; }
    private static void run(Check check) throws Exception {
        var inst = InstrumentationRegistry.getInstrumentation();
        Context app = inst.getTargetContext();
        Activity host = inst.startActivitySync(new Intent(app, AddComputerManually.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        FutureTask<Void> action = new FutureTask<>(() -> {
            Controls controls = new Controls(host);
            check.run(controls);
            return null;
        });
        try {
            inst.runOnMainSync(action);
            action.get();
        } finally {
            inst.runOnMainSync(host::finish);
        }
    }

    @Test public void menuItemClosesOpenMenuExactlyOnce() throws Exception {
        run(game -> {
            game.streamMenuOpen = true;
            game.connected = true;
            new GameShortcutRailController(game).executeRightDockItem(
                    StreamRightDockConfig.Item.function(StreamRightDockConfig.FN_MENU));
            assertFalse(game.streamMenuOpen);
            assertEquals(1, game.toggles);
        });
    }

    @Test public void refreshedDockChildStillDrags() throws Exception {
        run(game -> {
            game.dock = new LinearLayout(game.host);
            FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(100, 90);
            game.dock.setLayoutParams(lp);
            game.refreshRightDock();
            View old = game.dock.getChildAt(0);
            game.refreshRightDock();
            View child = game.dock.getChildAt(0);
            assertNotNull(child);
            assertNotSame(old, child);
            long now = SystemClock.uptimeMillis();
            for (int action : new int[]{MotionEvent.ACTION_DOWN, MotionEvent.ACTION_MOVE, MotionEvent.ACTION_CANCEL}) {
                MotionEvent event = MotionEvent.obtain(now, now+20, action, 5, action == 0 ? 10 : 140, 0);
                child.dispatchTouchEvent(event);
                event.recycle();
            }
            assertTrue("drag should move the refreshed dock", lp.topMargin > 0);
        });
    }

    @Test public void disablingEscapePassThroughUsesOnlyPhysicalKeyUp() throws Exception {
        run(game -> {
            game.prefConfig.externalKeyboardEscPassThrough = false;
            int keyboardId = -1;
            for (int id : InputDevice.getDeviceIds()) {
                InputDevice device = InputDevice.getDevice(id);
                if (device != null && id >= 0 && device.getKeyboardType() == InputDevice.KEYBOARD_TYPE_ALPHABETIC
                        && device.supportsSource(InputDevice.SOURCE_KEYBOARD)
                        && !device.supportsSource(InputDevice.SOURCE_GAMEPAD)) {
                    keyboardId = id;
                    break;
                }
            }
            assertTrue("AVD keyboard missing", keyboardId >= 0);
            for (int action : new int[]{KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP}) {
                KeyEvent esc = new KeyEvent(1L, 2L, action, KeyEvent.KEYCODE_ESCAPE, 0, 0, keyboardId, 1, 0,
                        InputDevice.SOURCE_KEYBOARD);
                assertTrue(game.dispatchKeyEvent(esc));
                assertEquals(action, game.backs);
            }
        });
    }

    @Test public void hidingBottomBarDropsStickyModifiers() throws Exception {
        run(game -> {
            LinearLayout bar = new LinearLayout(game.host);
            game.put("bottomShortcutBar", bar);
            game.put("bottomShortcutsEnabled", true);
            game.put("bottomStickyModifiers", (byte) 2);
            game.put("isHidingOverlays", true);
            game.call("updateBottomShortcuts");
            assertEquals(View.GONE, bar.getVisibility());
            assertEquals((byte) 0, game.get("bottomStickyModifiers"));
        });
    }

    @Test public void keyboardPreferenceChangeRebindsModifierLock() throws Exception {
        run(game -> {
            PcKeyboardView keyboard = new PcKeyboardView(game, null);
            keyboard.setVisibility(View.GONE);
            game.put("pcKeyboard", keyboard);
            SharedPreferences prefs = android.preference.PreferenceManager.getDefaultSharedPreferences(game);
            SharedPreferences.OnSharedPreferenceChangeListener listener =
                    (SharedPreferences.OnSharedPreferenceChangeListener) game.get("keyboardLayoutChange");
            boolean previous = prefs.getBoolean(StreamLayout.LOCK_MODS, false);
            try {
                for (boolean lock : new boolean[]{true, false}) {
                    prefs.edit().putBoolean(StreamLayout.LOCK_MODS, lock).apply();
                    listener.onSharedPreferenceChanged(prefs, StreamLayout.LOCK_MODS);
                    assertEquals(lock, read(keyboard, PcKeyboardView.class, "lockModifiers"));
                }
            } finally {
                prefs.edit().putBoolean(StreamLayout.LOCK_MODS, previous).apply();
            }
        });
    }

    @Test public void keyboardDismissalSchedulesSystemBarHide() throws Exception {
        run(game -> {
            FrameLayout root = new FrameLayout(game.host);
            game.streamView = new StreamView(game.host);
            root.addView(game.streamView);
            root.layout(0, 0, 800, 600);
            game.streamView.layout(0, 0, 800, 600);
            game.put("keyboardLayoutRoot", root);
            game.put("softwareKeyboardVisible", true);
            game.put("activityResumed", true);
            game.call("updateSoftwareKeyboardState");
            assertEquals(false, game.get("softwareKeyboardVisible"));
            Handler ui = game.getWindow().getDecorView().getHandler();
            Runnable hide = (Runnable) game.get("hideSystemUi");
            assertTrue(ui.hasCallbacks(hide));
            ui.removeCallbacks(hide);
        });
    }

    @Test public void editModeSettlesBeforePresetSwitch() throws Exception {
        run(game -> {
            FrameLayout layer = new FrameLayout(game.host);
            layer.layout(0, 0, 320, 640);
            game.virtualKeyOverlay = new VirtualKeyOverlayController(game, layer, null);
            game.virtualKeyOverlay.setEnabled(true, false);
            game.virtualKeyOverlay.setEditMode(true);
            assertTrue(game.virtualKeyOverlay.isEditMode());
            SeekBar opacity = (SeekBar) read(game.virtualKeyOverlay, VirtualKeyOverlayController.class, "opacitySeekBar");
            assertTrue(opacity.getParent().getParent() instanceof HorizontalScrollView);
            HorizontalScrollView scroll = (HorizontalScrollView) opacity.getParent().getParent();
            int width = 210;
            scroll.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
            scroll.layout(0, 0, width, scroll.getMeasuredHeight());
            scroll.scrollTo(Integer.MAX_VALUE / 2, 0);
            assertTrue(opacity.getRight() <= scroll.getScrollX() + width);
            game.call("finishVirtualLayoutEdits");
            assertFalse(game.virtualKeyOverlay.isEditMode());
        });
    }

    @Test public void virtualControlCannotReleaseHardwareControl() throws Exception {
        run(game -> {
            HeldRemoteKeys keys = (HeldRemoteKeys) game.get("keyOwners");
            short key = (short) 0x8011;
            keys.clear();
            try {
                assertTrue(game.trackVirtualKey(key, true));
                byte modifiers = keys.modifiers();
                assertNotEquals(0, modifiers);
                assertFalse(keys.press(7000, 113, key, modifiers));
                assertFalse(game.trackVirtualKey(key, false));
                assertTrue(keys.contains(key));
                assertEquals(modifiers, keys.modifiers());
                assertTrue(keys.release(7000, 113, key));
                assertEquals(0, keys.modifiers());
            } finally {
                keys.clear();
            }
        });
    }

    @Test public void gamepadSourceIsDistinctFromRemoteDpad() {
        for (int source : new int[]{InputDevice.SOURCE_GAMEPAD, InputDevice.SOURCE_JOYSTICK,
                InputDevice.SOURCE_DPAD, InputDevice.SOURCE_KEYBOARD}) {
            KeyEvent press = new KeyEvent(1, 2, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_LEFT,
                    0, 0, 9001, 0, 0, source);
            assertEquals(source == InputDevice.SOURCE_GAMEPAD || source == InputDevice.SOURCE_JOYSTICK,
                    Game.isStreamGamepadEvent(press));
        }
    }

    @Test public void javaHudSwitchesBetweenOffSimpleAndDetailed() throws Exception {
        run(game -> {
            game.put("isHidingOverlays", true);
            game.performanceOverlayView = new PerformanceOverlayView(game.host, null);
            PerformanceOverlayData.Row row = new PerformanceOverlayData.Row("Decoder", "60", "fps");
            PerformanceOverlayData data = new PerformanceOverlayData(java.util.Arrays.asList(row, row, row));
            game.hudMode = Game.HUD_MODE_OFF;
            game.renderJavaHud(data);
            assertFalse(game.performanceOverlayView.hasRows());
            game.hudMode = Game.HUD_MODE_SIMPLE;
            game.renderJavaHud(data);
            assertEquals(2, game.performanceOverlayView.getChildCount());
            game.hudMode = Game.HUD_MODE_DETAILED;
            game.renderJavaHud(data);
            assertSame(data, game.lastJavaHud);
            assertTrue(game.performanceOverlayView.getChildCount() >= 3);
            game.hudMode = Game.HUD_MODE_SIMPLE;
            game.renderJavaHud(game.lastJavaHud);
            assertEquals(2, game.performanceOverlayView.getChildCount());
        });
    }

    static class Capture extends NvConnection {
        int mouseX = -1, mouseY = -1, clicks, pens, penButtons;
        boolean penSupported;

        Capture(Context context) {
            super(context, new ComputerDetails.AddressTuple("127.0.0.1", 1), 2, "test",
                    new StreamConfiguration.Builder().build(), null, null, null);
        }
        @Override public void sendMousePosition(short x, short y, short w, short h) { mouseX = x; mouseY = y; }
        @Override public void sendMouseButtonDown(byte button) { clicks++; }
        @Override public void sendMouseButtonUp(byte button) { clicks++; }
        @Override public int sendPenEvent(byte eventType, byte toolType, byte buttons, float x, float y,
                float pressure, float major, float minor, short rotation, byte tilt) {
            pens++;
            penButtons = buttons;
            return penSupported ? 0 : MoonBridge.LI_ERR_UNSUPPORTED;
        }
    }

    private void penEvent(Controls game, Capture connection, int action, int buttons, int x, int y) throws Exception {
        game.conn = connection;
        game.put("grabbedInput", true);
        game.put("softwareKeyboardVisible", true);
        FrameLayout root = new FrameLayout(game.host);
        root.layout(0, 0, 1600, 920);
        game.streamView = new StreamView(game.host);
        root.addView(game.streamView);
        game.streamView.layout(100, 50, 740, 410);
        game.streamView.setPivotX(0);
        game.streamView.setPivotY(0);
        game.streamView.setScaleX(2);
        game.streamView.setScaleY(2);
        MotionEvent.PointerProperties prop = new MotionEvent.PointerProperties();
        prop.id = 0;
        prop.toolType = MotionEvent.TOOL_TYPE_STYLUS;
        MotionEvent.PointerCoords coords = new MotionEvent.PointerCoords();
        coords.x = x; coords.y = y;
        long time = SystemClock.uptimeMillis();
        MotionEvent event = MotionEvent.obtain(time, time, action, 1, new MotionEvent.PointerProperties[]{prop},
                new MotionEvent.PointerCoords[]{coords}, 0, buttons, 1, 1, 9001, 0, InputDevice.SOURCE_STYLUS, 0);
        try {
            Method handle = Game.class.getDeclaredMethod("handleMotionEvent", View.class, MotionEvent.class);
            handle.setAccessible(true);
            assertEquals(true, handle.invoke(game, root, event));
        } finally {
            event.recycle();
        }
    }

    @Test public void mouseFallbackUsesInverseZoomWhileImeVisible() throws Exception {
        run(game -> {
            Capture capture = new Capture(game.host);
            penEvent(game, capture, MotionEvent.ACTION_HOVER_MOVE, 0, 500, 350);
            assertEquals(200, capture.mouseX);
            assertEquals(150, capture.mouseY);
        });
    }

    @Test public void letterboxSideButtonStaysOnPenPath() throws Exception {
        run(game -> {
            Capture capture = new Capture(game.host);
            capture.penSupported = true;
            penEvent(game, capture, MotionEvent.ACTION_BUTTON_PRESS, MotionEvent.BUTTON_STYLUS_PRIMARY, 10, 10);
            assertEquals(1, capture.pens);
            assertEquals(MoonBridge.LI_PEN_BUTTON_PRIMARY, capture.penButtons);
            assertEquals(0, capture.clicks);
            assertEquals(-1, capture.mouseX);
        });
    }

    @Test public void hudCardsKeepIndependentFocusStates() throws Exception {
        run(game -> {
            LinearLayout root = new LinearLayout(game.host);
            StreamHudSegmentedPicker picker = new StreamHudSegmentedPicker(game.host, root, 1, mode -> {});
            for (LinearLayout card : (LinearLayout[]) read(picker, StreamHudSegmentedPicker.class, "cards")) {
                assertTrue(card.isFocusable());
                var bg = card.getBackground();
                bg.setState(new int[]{});
                var normal = bg.getCurrent();
                bg.setState(new int[]{android.R.attr.state_focused});
                assertNotSame(normal, bg.getCurrent());
            }
        });
    }
}
