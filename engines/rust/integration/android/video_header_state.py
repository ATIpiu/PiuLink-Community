from pathlib import Path
import shutil


def integrate(native):
    wire = Path(__file__).resolve().parents[1] / "wire"
    shutil.copy2(wire / "android_video_header_state.h",
                 native / "piulink_android_video_header_state.h")
    path = native / "VideoDepacketizer.c"
    code = path.read_text()
    anchor = '#include "piulink_android_video_recovery.h"'
    if code.count(anchor) != 1:
        raise RuntimeError("Unexpected Android video recovery include layout")
    if '#include "piulink_android_video_header_state.h"' not in code:
        code = code.replace(anchor, anchor + '\n#include "piulink_android_video_header_state.h"')

    old = r'''            switch (header.kind) {
            case 1: // Normal P-frame
                break;
            case 2: // IDR frame
                // For other codecs, we trust the frame header rather than parsing the bitstream
                // to determine if a given frame is an IDR frame.
                if (!(NegotiatedVideoFormat & (VIDEO_FORMAT_MASK_H264 | VIDEO_FORMAT_MASK_H265))) {
                    waitingForIdrFrame = false;
                    waitingForNextSuccessfulFrame = false;
                    frameType = FRAME_TYPE_IDR;
                }
                // Fall-through
            case 4: // Intra-refresh
            case 5: // P-frame with reference frames invalidated
                if (waitingForRefInvalFrame) {
                    Limelog("Next post-invalidation frame is: %d (%s-frame)\n",
                            frameIndex,
                            header.kind == 5 ? "P" : "I");
                    waitingForRefInvalFrame = false;
                    waitingForNextSuccessfulFrame = false;
                }
                break;
            case 104: // Sunshine hardcoded header
                break;
            default:
                Limelog("Unrecognized frame type: %d", header.kind);
                LC_ASSERT_VT(false);
                break;
            }'''
    new = r'''            uint32_t headerAction = pl_android_video_header_state(header.kind,
                    (NegotiatedVideoFormat & (VIDEO_FORMAT_MASK_H264 | VIDEO_FORMAT_MASK_H265)) != 0,
                    waitingForRefInvalFrame);
            if (!(headerAction & PL_ANDROID_VIDEO_RECOGNIZED_KIND)) {
                Limelog("Unrecognized frame type: %d", header.kind);
                LC_ASSERT_VT(false);
            }
            if (headerAction & PL_ANDROID_VIDEO_CLEAR_IDR_WAIT) waitingForIdrFrame = false;
            if (headerAction & PL_ANDROID_VIDEO_CLEAR_RFI_WAIT) waitingForRefInvalFrame = false;
            if (headerAction & PL_ANDROID_VIDEO_CLEAR_NEXT_SUCCESS_WAIT) waitingForNextSuccessfulFrame = false;
            if (headerAction & PL_ANDROID_VIDEO_SET_FRAME_IDR) frameType = FRAME_TYPE_IDR;
            if (headerAction & PL_ANDROID_VIDEO_RFI_SATISFIED) {
                Limelog("Next post-invalidation frame is: %d (%s-frame)\n",
                        frameIndex, header.kind == 5 ? "P" : "I");
            }'''
    if code.count(old) == 1:
        code = code.replace(old, new)
    elif code.count(new) != 1:
        raise RuntimeError("Unexpected modern frame-header state dispatch")
    path.write_text(code)
