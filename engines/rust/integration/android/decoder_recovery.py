from pathlib import Path


def integrate(project, core):
    java = project / "app/src/main/java/com/limelight"
    bridge = java / "nvstream/jni/MoonBridge.java"
    code = bridge.read_text()
    declaration = "    public static native int rustDecoderRecovery(int current, int exceptionKind);"
    if "rustDecoderRecovery(" not in code:
        anchor = "    public static native void stopConnection();"
        if code.count(anchor) != 1:
            raise RuntimeError("Unexpected MoonBridge native declaration layout")
        bridge.write_text(code.replace(anchor, anchor + "\n" + declaration))

    renderer = java / "binding/video/MediaCodecDecoderRenderer.java"
    code = renderer.read_text()
    marker = "    // Returns true if the exception is transient\n"
    if "private boolean scheduleDecoderRecovery(" not in code:
        method = """    private boolean scheduleDecoderRecovery(int exceptionKind, IllegalStateException e) {
        while (true) {
            int current = codecRecoveryType.get();
            int next = MoonBridge.rustDecoderRecovery(current, exceptionKind);
            if (next < 0) {
                throw new IllegalStateException("Unexpected codec recovery type: " + current);
            }
            if (next == current) return false;
            if (codecRecoveryType.compareAndSet(current, next)) {
                if (exceptionKind == 1) {
                    LimeLog.info(current == CR_RECOVERY_TYPE_FLUSH ?
                            "Decoder flush promoted to restart for recoverable CodecException" :
                            "Decoder requires restart for recoverable CodecException");
                } else if (exceptionKind == 2) {
                    LimeLog.info(current == CR_RECOVERY_TYPE_FLUSH ?
                            "Decoder flush promoted to reset for non-recoverable CodecException" :
                            current == CR_RECOVERY_TYPE_RESTART ?
                                    "Decoder restart promoted to reset for non-recoverable CodecException" :
                                    "Decoder requires reset for non-recoverable CodecException");
                } else {
                    LimeLog.info(current == CR_RECOVERY_TYPE_FLUSH ?
                            "Decoder flush promoted to reset for IllegalStateException" :
                            current == CR_RECOVERY_TYPE_RESTART ?
                                    "Decoder restart promoted to reset for IllegalStateException" :
                                    "Decoder requires reset for IllegalStateException");
                }
                e.printStackTrace();
                return false;
            }
        }
    }

"""
        if code.count(marker) != 1:
            raise RuntimeError("Unexpected decoder exception handler layout")
        code = code.replace(marker, method + marker)

    start_text = "        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP && e instanceof CodecException) {"
    start = code.index(start_text, code.index("private boolean handleDecoderException"))
    end = code.index("        // Only throw if we're not in the middle of codec recovery", start)
    replacement = """        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP && e instanceof CodecException) {
            CodecException codecExc = (CodecException) e;

            if (codecExc.isTransient()) {
                // We'll let transient exceptions go
                LimeLog.warning(codecExc.getDiagnosticInfo());
                return true;
            }

            LimeLog.severe(codecExc.getDiagnosticInfo());
            if (codecRecoveryAttempts < CR_MAX_TRIES) {
                return scheduleDecoderRecovery(codecExc.isRecoverable() ? 1 : 2, e);
            }
        } else if (codecRecoveryAttempts < CR_MAX_TRIES) {
            // CodecException is an IllegalStateException, so retain the legacy branch for all
            // other failures and for Android versions without CodecException support.
            return scheduleDecoderRecovery(0, e);
        }

"""
    if code[start:end] != replacement:
        code = code[:start] + replacement + code[end:]
        renderer.write_text(code)

    native = core / "callbacks.c"
    code = native.read_text()
    if "Java_com_limelight_nvstream_jni_MoonBridge_rustDecoderRecovery" not in code:
        code = code.rstrip() + "\n\n" + Path(__file__).with_suffix(".inc").read_text().rstrip() + "\n"
        native.write_text(code)
