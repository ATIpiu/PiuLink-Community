from pathlib import Path
import shutil


def integrate(native):
    wire = Path(__file__).resolve().parents[1] / "wire"
    shutil.copy2(wire / "android_video_rfi.h", native / "piulink_android_video_rfi.h")
    path = native / "RtpVideoQueue.c"
    code = path.read_text()
    anchor = '#include "piulink_android_video_transition.h"'
    if code.count(anchor) != 1:
        raise RuntimeError("Unexpected Android Rust video transition include")
    if '#include "piulink_android_video_rfi.h"' not in code:
        code = code.replace(anchor, anchor + '\n#include "piulink_android_video_rfi.h"')

    old = """    // FEC recovery packets are synthesized by us, so don't use them to determine OOS data
    if (!isFecRecovery) {
        if (outOfSequence) {
            // This packet was received after a higher sequence number packet, so note that we
            // received an out of order packet to disable our speculative RFI recovery logic.
            queue->lastOosFramePresentationTimestamp = newEntry->presentationTimeMs;
            if (!queue->receivedOosData) {
                Limelog("Leaving speculative RFI mode after OOS video data at frame %u\\n",
                        queue->currentFrameNumber);
                queue->receivedOosData = true;
            }
        }
        else if (queue->receivedOosData && newEntry->presentationTimeMs > queue->lastOosFramePresentationTimestamp + SPECULATIVE_RFI_COOLDOWN_PERIOD_MS) {
            Limelog("Entering speculative RFI mode after sequenced video data at frame %u\\n",
                    queue->currentFrameNumber);
            queue->receivedOosData = false;
        }
    }
"""
    if code.count(old) != 1:
        raise RuntimeError("Unexpected Android OOS RFI packet policy")
    new = """    int rfiEvent = pl_android_video_rfi_packet(&queue->receivedOosData,
            &queue->lastOosFramePresentationTimestamp, newEntry->presentationTimeMs,
            outOfSequence, isFecRecovery);
    if (rfiEvent == PL_ANDROID_VIDEO_RFI_LEFT_SPECULATIVE) {
        Limelog("Leaving speculative RFI mode after OOS video data at frame %u\\n",
                queue->currentFrameNumber);
    }
    else if (rfiEvent == PL_ANDROID_VIDEO_RFI_ENTERED_SPECULATIVE) {
        Limelog("Entering speculative RFI mode after sequenced video data at frame %u\\n",
                queue->currentFrameNumber);
    }
"""
    code = code.replace(old, new)

    old = """    if (queue->reportedLostFrame && !queue->receivedOosData) {
        queue->receivedOosData = true;
        queue->lastOosFramePresentationTimestamp = queue->pendingFecBlockList.head->presentationTimeMs;
        Limelog("Leaving speculative RFI mode due to incorrect loss prediction of frame %u\\n", queue->currentFrameNumber);
    }
"""
    if code.count(old) != 1:
        raise RuntimeError("Unexpected Android speculative loss correction")
    new = """    if (pl_android_video_rfi_correct_prediction(queue->reportedLostFrame,
            &queue->receivedOosData,
            &queue->lastOosFramePresentationTimestamp,
            queue->pendingFecBlockList.head->presentationTimeMs)) {
        Limelog("Leaving speculative RFI mode due to incorrect loss prediction of frame %u\\n", queue->currentFrameNumber);
    }
"""
    code = code.replace(old, new)
    path.write_text(code)
