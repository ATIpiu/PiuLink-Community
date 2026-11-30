from pathlib import Path
import shutil


def integrate(native):
    wire = Path(__file__).resolve().parents[1] / "wire"
    shutil.copy2(wire / "android_video_recovery.h",
                 native / "piulink_android_video_recovery.h")
    path = native / "VideoDepacketizer.c"
    code = path.read_text()
    anchor = '#include "Limelight-internal.h"'
    if code.count(anchor) != 1:
        raise RuntimeError("Unexpected Android video depacketizer include layout")
    if '#include "piulink_android_video_recovery.h"' not in code:
        code = code.replace(anchor, anchor + '\n#include "piulink_android_video_recovery.h"')
    start = code.index("// Cleanup frame state and set that we're waiting for an IDR Frame\nstatic void dropFrameState(void) {")
    end = code.index("\n// Cleanup the list of decode units", start)
    original = code[start:end]
    if ("consecutiveFrameDrops == CONSECUTIVE_DROP_LIMIT" not in original and
            "pl_android_video_drop_frame_policy(" not in original):
        raise RuntimeError("Unexpected Android consecutive drop policy")
    replacement = r'''// Cleanup frame state and set that we're waiting for an IDR Frame
static void dropFrameState(void) {
    // This may only be called at frame boundaries
    LC_ASSERT(!decodingFrame);

    // We're dropping frame state now
    dropStatePending = false;

    uint32_t action = pl_android_video_drop_frame_policy(
            strictIdrFrameWait, idrFrameProcessed, waitingForIdrFrame,
            &consecutiveFrameDrops, CONSECUTIVE_DROP_LIMIT);
    if (action & PL_ANDROID_VIDEO_WAIT_FOR_IDR) {
        waitingForIdrFrame = true;
    }
    if (action & PL_ANDROID_VIDEO_WAIT_FOR_RFI) {
        waitingForRefInvalFrame = true;
    }
    if (action & PL_ANDROID_VIDEO_REQUEST_IDR) {
        Limelog("Reached consecutive drop limit\n");
        LiRequestIdrFrame();
    }

    cleanupFrameState();
}
'''
    code = code[:start] + replacement + code[end:]
    path.write_text(code)
