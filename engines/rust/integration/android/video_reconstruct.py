from pathlib import Path
import shutil


def integrate(native):
    wire = Path(__file__).resolve().parents[1] / "wire"
    shutil.copy2(wire / "android_video_reconstruct.h",
                 native / "piulink_android_video_reconstruct.h")
    path = native / "RtpVideoQueue.c"
    code = path.read_text()
    anchor = '#include "piulink_portable.h"'
    if code.count(anchor) != 1:
        raise RuntimeError("Unexpected Rust video queue include layout")
    if '#include "piulink_android_video_reconstruct.h"' not in code:
        code = code.replace(anchor, anchor + '\n#include "piulink_android_video_reconstruct.h"')
    start = code.index("    unsigned int totalPackets = queue->bufferDataPackets + queue->bufferParityPackets;",
                       code.index("static int reconstructFrame(PRTP_VIDEO_QUEUE queue) {"))
    end = code.index("    unsigned char** packets = calloc(totalPackets, sizeof(unsigned char*));", start)
    replacement = r'''    unsigned int totalPackets = queue->bufferDataPackets + queue->bufferParityPackets;
    unsigned int neededPackets;
    int ret;

    LC_ASSERT(totalPackets == U16(queue->bufferHighestSequenceNumber - queue->bufferLowestSequenceNumber) + 1U);
    LC_ASSERT(totalPackets - queue->bufferDataPackets <= queue->bufferParityPackets);

#ifdef FEC_VALIDATION_MODE
    const bool validation = true;
#else
    const bool validation = false;
#endif
    neededPackets = queue->bufferDataPackets +
            (validation && queue->fecPercentage ? 1U : 0U);
    LC_ASSERT(totalPackets - neededPackets <= queue->bufferParityPackets);

    int policy = pl_android_video_reconstruct_policy(
            queue->bufferDataPackets, queue->bufferParityPackets,
            queue->pendingFecBlockList.count, queue->missingPackets,
            queue->reportedLostFrame, queue->receivedOosData, queue->fecPercentage,
            queue->receivedDataPackets, AppVersionQuad[0], validation);
    if (policy == PL_ANDROID_VIDEO_PREDICT_LOSS) {
        notifyFrameLost(queue->currentFrameNumber, true);
        queue->reportedLostFrame = true;
        return -1;
    }
    if (policy == PL_ANDROID_VIDEO_WAIT) {
        if (!queue->reportedLostFrame && !queue->receivedOosData) {
            LC_ASSERT(neededPackets - queue->pendingFecBlockList.count <=
                    U16(queue->bufferHighestSequenceNumber - queue->receivedHighestSequenceNumber));
        }
        return -1;
    }

    // If we make it here and reported a lost frame, we lied to the host. This can happen if we happen
    // to get unlucky and this particular frame happens to be the one with OOS data.
    LC_ASSERT(queue->missingPackets <= queue->bufferParityPackets);
    LC_ASSERT(!queue->reportedLostFrame || queue->receivedOosData);
    if (queue->reportedLostFrame && !queue->receivedOosData) {
        queue->receivedOosData = true;
        queue->lastOosFramePresentationTimestamp = queue->pendingFecBlockList.head->presentationTimeMs;
        Limelog("Leaving speculative RFI mode due to incorrect loss prediction of frame %u\n", queue->currentFrameNumber);
    }

    if (policy == PL_ANDROID_VIDEO_COMPLETE_WITHOUT_FEC) {
        return 0;
    }
    if (policy == PL_ANDROID_VIDEO_FEC_UNSUPPORTED) {
        Limelog("FEC recovery not supported on Gen %d servers\n", AppVersionQuad[0]);
        return -1;
    }
    LC_ASSERT(policy == PL_ANDROID_VIDEO_RUN_FEC);

'''
    code = code[:start] + replacement + code[end:]
    path.write_text(code)
