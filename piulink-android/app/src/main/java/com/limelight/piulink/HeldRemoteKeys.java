package com.limelight.piulink;

/** Delegates held remote key refcounting & modifier tracking to pure Rust (`android_app/input.rs`). */
public final class HeldRemoteKeys {
    public synchronized boolean press(int device, int source, short key, byte modifier) {
        return PiuLinkRustBridge.nativeHeldKeysPress(device, source, key, modifier);
    }

    public synchronized boolean release(int device, int source, short key) {
        return PiuLinkRustBridge.nativeHeldKeysRelease(device, source, key);
    }

    public synchronized boolean contains(short key) {
        return PiuLinkRustBridge.nativeHeldKeysContains(key);
    }

    public synchronized byte modifiers() {
        return PiuLinkRustBridge.nativeHeldKeysModifiers();
    }

    public synchronized void clear() {
        PiuLinkRustBridge.nativeHeldKeysClear();
    }
}
