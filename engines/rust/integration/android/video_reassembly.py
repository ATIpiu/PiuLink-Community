from pathlib import Path
import shutil


def adapt(code, guard_after_anchor=None):
    anchor = '#include "piulink_android_video_final_gate.h"'
    if code.count(anchor) != 1:
        raise RuntimeError("Unexpected Android final-gate include layout")
    include = '#include "piulink_android_video_reassembly.h"'
    if include not in code:
        code = code.replace(anchor, anchor + "\n" + include)

    guard = r'''#if LBQ_SUCCESS != PL_ANDROID_REASSEMBLY_LBQ_SUCCESS || \
    LBQ_INTERRUPTED != PL_ANDROID_REASSEMBLY_LBQ_INTERRUPTED || \
    LBQ_BOUND_EXCEEDED != PL_ANDROID_REASSEMBLY_LBQ_BOUND_EXCEEDED
#error "Rust decode-unit disposition codes must match LinkedBlockingQueue.h"
#endif
'''
    guard_anchor = guard_after_anchor or include
    if guard not in code:
        if code.count(guard_anchor) != 1:
            raise RuntimeError("Unexpected decode-unit queue code-definition anchor")
        code = code.replace(guard_anchor, guard_anchor + "\n" + guard)

    old_branch = r'''            if ((VideoCallbacks.capabilities & CAPABILITY_DIRECT_SUBMIT) == 0) {
                if (LbqOfferQueueItem(&decodeUnitQueue, qdu, &qdu->entry) == LBQ_BOUND_EXCEEDED) {
                    Limelog("Video decode unit queue overflow\n");

                    // RFI recovery is not supported here
                    waitingForIdrFrame = true;

                    // Clear NAL state for the frame that we failed to enqueue
                    nalChainHead = qdu->decodeUnit.bufferList;
                    nalChainDataLength = qdu->decodeUnit.fullLength;
                    dropFrameState();

                    // Free the DU we were going to queue
                    free(qdu);

                    // Free all frames in the decode unit queue
                    freeDecodeUnitList(LbqFlushQueueItems(&decodeUnitQueue));

                    // Request an IDR frame to recover
                    LiRequestIdrFrame();
                    return;
                }
            }
            else {
                // Submit the frame to the decoder
                validateDecodeUnitForPlayback(&qdu->decodeUnit);
                LiCompleteVideoFrame(qdu, VideoCallbacks.submitDecodeUnit(&qdu->decodeUnit));
            }'''
    new_branch = r'''            if ((VideoCallbacks.capabilities & CAPABILITY_DIRECT_SUBMIT) == 0) {
                int queueResult = LbqOfferQueueItem(&decodeUnitQueue, qdu, &qdu->entry);
                uint32_t disposition = pl_android_video_reassembly_disposition(queueResult);
                switch (disposition) {
                case PL_ANDROID_REASSEMBLY_QUEUE_ACCEPTED:
                    break;
                case PL_ANDROID_REASSEMBLY_QUEUE_OVERFLOW:
                    Limelog("Video decode unit queue overflow\n");

                    // RFI recovery is not supported here
                    waitingForIdrFrame = true;

                    // Clear NAL state for the frame that we failed to enqueue
                    nalChainHead = qdu->decodeUnit.bufferList;
                    nalChainDataLength = qdu->decodeUnit.fullLength;
                    dropFrameState();

                    // Free the DU we were going to queue
                    free(qdu);

                    // Free all frames in the decode unit queue
                    freeDecodeUnitList(LbqFlushQueueItems(&decodeUnitQueue));

                    // Request an IDR frame to recover
                    LiRequestIdrFrame();
                    return;
                case PL_ANDROID_REASSEMBLY_QUEUE_INTERRUPTED:
                case PL_ANDROID_REASSEMBLY_QUEUE_REJECTED:
                default:
                    // The queue did not take ownership of this decode unit.
                    LiCompleteVideoFrame(qdu, DR_CLEANUP);
                    return;
                }
            }
            else {
                // Submit the frame to the decoder
                validateDecodeUnitForPlayback(&qdu->decodeUnit);
                LiCompleteVideoFrame(qdu, VideoCallbacks.submitDecodeUnit(&qdu->decodeUnit));
            }'''
    if code.count(new_branch) == 1:
        pass
    elif code.count(old_branch) == 1:
        code = code.replace(old_branch, new_branch)
    else:
        raise RuntimeError("Unexpected Android decode-unit queue admission branch")
    return code


def integrate(native):
    wire = Path(__file__).resolve().parents[1] / "wire"
    shutil.copy2(wire / "android_video_reassembly.h",
                 native / "piulink_android_video_reassembly.h")
    path = native / "VideoDepacketizer.c"
    path.write_text(adapt(path.read_text()))
