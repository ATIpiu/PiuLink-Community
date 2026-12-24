package com.limelight;

import android.accessibilityservice.AccessibilityService;
import android.view.KeyEvent;
import android.view.accessibility.AccessibilityEvent;
import android.content.SharedPreferences;
import android.preference.PreferenceManager;

public class KeyInterceptorService extends AccessibilityService {

    public static volatile boolean isServiceRunning = false;
    public static volatile KeyInterceptorService instance = null;
    private SharedPreferences prefs;
    private boolean filteringEnabled;

    @Override
    public void onCreate() {
        super.onCreate();
        prefs = PreferenceManager.getDefaultSharedPreferences(this);
    }

    @Override
    protected void onServiceConnected() {
        super.onServiceConnected();
        isServiceRunning = true;
        instance = this;

        // Disable key filtering by default on start unless a game session is active
        Game game = Game.activeInstance;
        updateKeyFiltering(game != null && game.isSessionActive());
    }

    @Override
    public void onDestroy() {
        isServiceRunning = false;
        instance = null;
        super.onDestroy();
    }

    public void updateKeyFiltering(boolean enable) {
        Game owner = Game.activeInstance;
        boolean wantEnable = enable && owner != null && owner.isSessionActive() && prefs != null &&
                prefs.getBoolean("checkbox_keyboard_interceptor", false);
        filteringEnabled = false;
        try {
            android.accessibilityservice.AccessibilityServiceInfo info = getServiceInfo();
            if (info != null) {
                if (wantEnable) {
                    info.flags |= android.accessibilityservice.AccessibilityServiceInfo.FLAG_REQUEST_FILTER_KEY_EVENTS;
                } else {
                    info.flags &= ~android.accessibilityservice.AccessibilityServiceInfo.FLAG_REQUEST_FILTER_KEY_EVENTS;
                }
                setServiceInfo(info);
                filteringEnabled = wantEnable;
                return;
            }
            if (wantEnable) {
                LimeLog.warning("KeyInterceptorService.updateKeyFiltering: AccessibilityServiceInfo unavailable");
                onFilteringEnableFailed();
            }
        } catch (Exception e) {
            LimeLog.warning("KeyInterceptorService.updateKeyFiltering failed: " + e);
            if (wantEnable) {
                onFilteringEnableFailed();
            }
        }
    }

    private void onFilteringEnableFailed() {
        if (prefs != null) {
            prefs.edit().putBoolean("checkbox_keyboard_interceptor", false).apply();
        }
        new android.os.Handler(android.os.Looper.getMainLooper()).post(() ->
                android.widget.Toast.makeText(getApplicationContext(),
                        R.string.key_interceptor_enable_failed,
                        android.widget.Toast.LENGTH_LONG).show());
    }

    @Override
    public void onAccessibilityEvent(AccessibilityEvent event) {
        // We do not need to handle accessibility events
    }

    @Override
    public void onInterrupt() {
        updateKeyFiltering(false);
    }

    @Override
    protected boolean onKeyEvent(KeyEvent event) {
        try {
            if (prefs == null) {
                prefs = PreferenceManager.getDefaultSharedPreferences(this);
            }
            if (!prefs.getBoolean("checkbox_keyboard_interceptor", false)) {
                return super.onKeyEvent(event);
            }

            Game game = Game.activeInstance;
            if (filteringEnabled && game != null && game.isSessionActive()) {
                int keyCode = event.getKeyCode();
                if (KeyEvent.isGamepadButton(keyCode)) return false;
                
                // Exclude power, volume, and system navigation keys (Home, Back)
                if (keyCode == KeyEvent.KEYCODE_POWER ||
                    keyCode == KeyEvent.KEYCODE_VOLUME_UP ||
                    keyCode == KeyEvent.KEYCODE_VOLUME_DOWN ||
                    keyCode == KeyEvent.KEYCODE_VOLUME_MUTE ||
                    keyCode == KeyEvent.KEYCODE_HOME ||
                    keyCode == KeyEvent.KEYCODE_BACK) {
                    return super.onKeyEvent(event);
                }

                // DPAD keys must remain in the normal Activity/View dispatch path. Game uses
                // left/right for its stream overlays and focused TV controls use all four
                // directions. Consuming them here bypasses both of those handlers.
                if (keyCode >= KeyEvent.KEYCODE_DPAD_UP &&
                        keyCode <= KeyEvent.KEYCODE_DPAD_CENTER) {
                    return super.onKeyEvent(event);
                }

                // Forward the event to the active Game activity
                return game.handleAccessibilityKeyEvent(event);
            }
        } catch (Exception e) {
            // Prevent accessibility service from crashing and disabling itself
            LimeLog.warning("KeyInterceptorService.onKeyEvent failed: " + e);
        }
        return super.onKeyEvent(event);
    }
}
