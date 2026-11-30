from pathlib import Path
import shutil


def once(code, old, new):
    if code.count(old) != 1:
        raise RuntimeError(f"Expected one Android video transition anchor, found {code.count(old)}: {old[:80]!r}")
    return code.replace(old, new)


def integrate(native):
    wire = Path(__file__).resolve().parents[1] / "wire"
    shutil.copy2(wire / "android_video_transition.h",
                 native / "piulink_android_video_transition.h")
    path = native / "RtpVideoQueue.c"
    code = path.read_text()
    anchor = '#include "piulink_android_video_reconstruct.h"'
    if code.count(anchor) != 1:
        raise RuntimeError("Unexpected Rust video queue include layout")
    if '#include "piulink_android_video_transition.h"' not in code:
        code = code.replace(anchor, anchor + '\n#include "piulink_android_video_transition.h"')

    code = once(code,
        """    if (nvPacket->frameIndex == queue->currentFrameNumber && fecCurrentBlockNumber < queue->multiFecCurrentBlockNumber) {
        // Reject FEC blocks behind our current block number
        return RTPF_RET_REJECTED;
    }
""",
        """    uint8_t expectedFecBlockNumber = (queue->currentFrameNumber == nvPacket->frameIndex ? queue->multiFecCurrentBlockNumber : 0);
    int transition = pl_android_video_transition(queue->currentFrameNumber, nvPacket->frameIndex,
            queue->multiFecCurrentBlockNumber, fecCurrentBlockNumber,
            queue->pendingFecBlockList.count, queue->multiFecLastBlockNumber);
    if (transition == PL_ANDROID_VIDEO_REJECT_OLD_BLOCK) {
        return RTPF_RET_REJECTED;
    }
""")
    code = once(code,
        """    if (queue->pendingFecBlockList.count == 0 || queue->currentFrameNumber != nvPacket->frameIndex ||
            queue->multiFecCurrentBlockNumber != fecCurrentBlockNumber) {""",
        """    if (transition != PL_ANDROID_VIDEO_CONTINUE_BLOCK) {""")
    code = once(code,
        """                if (queue->currentFrameNumber == nvPacket->frameIndex) {
                    // Discard any unsubmitted buffers from the previous frame""",
        """                if (transition == PL_ANDROID_VIDEO_SKIP_MISSED_MULTI_BLOCK) {
                    // Discard any unsubmitted buffers from the previous frame""")
    code = once(code,
        """        uint8_t expectedFecBlockNumber = (queue->currentFrameNumber == nvPacket->frameIndex ? queue->multiFecCurrentBlockNumber : 0);
        if (fecCurrentBlockNumber != expectedFecBlockNumber) {""",
        """        if (transition == PL_ANDROID_VIDEO_SKIP_MISSING_BLOCKS) {""")
    code = once(code,
        """            if (queue->currentFrameNumber + 1 != nvPacket->frameIndex || !queue->reportedLostFrame) {""",
        """            if (pl_android_video_should_report_gap(queue->currentFrameNumber,
                    nvPacket->frameIndex, queue->reportedLostFrame)) {""")
    path.write_text(code)
