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
        bridge.write_text(code)

    native = core / "callbacks.c"
    code = native.read_text()
    entry = "Java_com_limelight_nvstream_jni_MoonBridge_rustAutoBitrateStartup"
    if entry not in code:
        code = code.rstrip() + "\n\n" + Path(__file__).with_suffix(".inc").read_text().rstrip() + "\n"
        native.write_text(code)
