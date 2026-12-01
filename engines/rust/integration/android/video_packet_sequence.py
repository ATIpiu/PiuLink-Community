from pathlib import Path
import shutil


def integrate(native):
    wire = Path(__file__).resolve().parents[1] / "wire"
    shutil.copy2(wire / "android_video_packet_sequence.h",
                 native / "piulink_android_video_packet_sequence.h")
    path = native / "VideoDepacketizer.c"
    code = path.read_text()
    anchor = '#include "piulink_android_video_header_state.h"'
    if code.count(anchor) != 1:
        raise RuntimeError("Unexpected Android video header-state include layout")
    include = '#include "piulink_android_video_packet_sequence.h"'
    if include not in code:
        code = code.replace(anchor, anchor + "\n" + include)

    old_stale = r'''    // Drop packets from a previously corrupt frame
    if (isBefore32(frameIndex, nextFrameNumber)) {
        return;
    }

    // The FEC queue can sometimes recover corrupt frames (see comments in RtpFecQueue).
    // It almost always detects them before they get to us, but in case it doesn't
    // the streamPacketIndex not matching correctly should find nearly all of the rest.
    if (isBefore24(streamPacketIndex, U24(lastPacketInStream + 1)) ||
            (!(flags & FLAG_SOF) && streamPacketIndex != U24(lastPacketInStream + 1))) {'''
    new_stale = r'''    uint32_t packetAction = pl_android_video_packet_sequence(frameIndex, nextFrameNumber,
            streamPacketIndex, lastPacketInStream, (flags & FLAG_SOF) != 0, firstPacket);

    // Drop packets from a previously corrupt frame
    if (packetAction & PL_ANDROID_VIDEO_DROP_OLD_FRAME) {
        return;
    }

    // The FEC queue can sometimes recover corrupt frames (see comments in RtpFecQueue).
    // It almost always detects them before they get to us, but in case it doesn't
    // the streamPacketIndex not matching correctly should find nearly all of the rest.
    if (packetAction & PL_ANDROID_VIDEO_CORRUPT_STREAM_SEQUENCE) {'''
    if code.count(new_stale) == 1:
        pass
    elif code.count(old_stale) == 1:
        code = code.replace(old_stale, new_stale)
    else:
        raise RuntimeError("Unexpected Android packet sequence decision block")

    old_gap = r'''        if (isBefore32(nextFrameNumber, frameIndex)) {'''
    new_gap = r'''        if (packetAction & PL_ANDROID_VIDEO_FRAME_GAP) {'''
    if code.count(new_gap) == 1:
        pass
    elif code.count(old_gap) == 1:
        code = code.replace(old_gap, new_gap)
    else:
        raise RuntimeError("Unexpected Android frame-gap decision block")

    path.write_text(code)
