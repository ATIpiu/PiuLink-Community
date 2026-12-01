from pathlib import Path


def integrate(project, core):
    bridge = project / "app/src/main/java/com/limelight/nvstream/jni/MoonBridge.java"
    code = bridge.read_text()
    method = "    public static native long rustAutoBitrateStartup(int route, int width, int height, int fps,\n" \
             "            int downstreamEstimateKbps, boolean saveDataOnMetered, int tuning, boolean vpnInvite);"
    if "rustAutoBitrateStartup(" not in code:
        anchor = "    public static native void stopConnection();"
        if code.count(anchor) != 1:
            raise RuntimeError("Unexpected MoonBridge native declaration layout")
        code = code.replace(anchor, anchor + "\n" + method)
    feedback_methods = "    public static native boolean rustAutoBitrateFeedbackInit(byte[] state, boolean vpn, int startup, int bandwidth, boolean hold);\n" \
                       "    public static native int rustAutoBitrateFeedbackStep(byte[] state, int applied, int received, int lost, int frames, int rtt, long now);"
    if "rustAutoBitrateFeedbackStep(" not in code:
        anchor = "    public static native void stopConnection();"
        if code.count(anchor) != 1:
            raise RuntimeError("Unexpected MoonBridge native declaration layout")
        code = code.replace(anchor, anchor + "\n" + feedback_methods)
    if code != bridge.read_text():
        bridge.write_text(code)

    native = core / "callbacks.c"
    code = native.read_text()
    entry = "Java_com_limelight_nvstream_jni_MoonBridge_rustAutoBitrateStartup"
    if entry not in code:
        code = code.rstrip() + "\n\n" + Path(__file__).with_suffix(".inc").read_text().rstrip() + "\n"
        native.write_text(code)
    if "rustAutoBitrateFeedbackStep" not in code:
        code = code.rstrip() + "\n\n" + Path(__file__).with_name("auto_bitrate_feedback.inc").read_text().rstrip() + "\n"
        native.write_text(code)
    if "extern bool pl_android_auto_bitrate_feedback_init" in code:
        if "#define PL_ANDROID_FEEDBACK_STATE_BYTES 88" not in code:
            code = code.replace("extern bool pl_android_auto_bitrate_feedback_init",
                                "#define PL_ANDROID_FEEDBACK_STATE_BYTES 88\nextern bool pl_android_auto_bitrate_feedback_init")
        code = code.replace("GetArrayLength(env, state) != 88", "GetArrayLength(env, state) != PL_ANDROID_FEEDBACK_STATE_BYTES")
        code = code.replace("uint8_t bytes[88]", "uint8_t bytes[PL_ANDROID_FEEDBACK_STATE_BYTES]")
        native.write_text(code)
