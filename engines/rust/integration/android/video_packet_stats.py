from pathlib import Path
import shutil


def integrate(native):
    wire = Path(__file__).resolve().parents[1] / "wire"
    shutil.copy2(wire / "android_video_packet_stats.h",
                 native / "piulink_android_video_packet_stats.h")

    path = native / "RtpVideoQueue.c"
    code = path.read_text()
    anchor = '#include "piulink_android_video_transition.h"'
    include = '#include "piulink_android_video_packet_stats.h"'
    if code.count(anchor) != 1:
        raise RuntimeError("Unexpected Android video transition include")
    if include not in code:
        code = code.replace(anchor, anchor + "\n" + include)

    start_marker = "        // Update total missing packet count\n"
    end_marker = "        // Try to submit this frame. If we haven't received enough packets,\n"
    replacement = """        // Update total missing packet count with Rust's sequence-wrap-aware transition.
        PlAndroidVideoPacketStats beforeStats = {
            queue->receivedHighestSequenceNumber,
            queue->missingPackets,
            queue->receivedDataPackets,
            queue->receivedParityPackets,
        };
        PlAndroidVideoPacketStats afterStats;
        uint32_t statsAction = pl_android_video_packet_stats(packet->sequenceNumber,
                queue->bufferLowestSequenceNumber, queue->bufferFirstParitySequenceNumber,
                queue->pendingFecBlockList.count, &beforeStats, &afterStats);

        if (statsAction & PL_ANDROID_VIDEO_STATS_FIRST_ACCEPTED_PACKET) {
            // Initialize counts and highest seqnum on the first packet.
            LC_ASSERT(queue->missingPackets == 0);
            LC_ASSERT(queue->receivedHighestSequenceNumber == 0);
        }
        else if (!(statsAction & PL_ANDROID_VIDEO_STATS_NEW_HIGHEST_SEQUENCE)) {
            // An accepted packet behind the high-water mark fills a previously missing slot.
            LC_ASSERT(queue->missingPackets > 0);
        }

        // We explicitly assert less-than because this packet was admitted to the queue.
        LC_ASSERT(afterStats.missing_packets < queue->bufferDataPackets + queue->bufferParityPackets);
        if (statsAction & PL_ANDROID_VIDEO_STATS_DATA_PACKET) {
            LC_ASSERT(afterStats.received_data_packets <= queue->bufferDataPackets);
        }
        else {
            LC_ASSERT(afterStats.received_parity_packets <= queue->bufferParityPackets);
        }

        queue->missingPackets = afterStats.missing_packets;
        queue->receivedHighestSequenceNumber = afterStats.received_highest_sequence_number;
        queue->receivedDataPackets = afterStats.received_data_packets;
        queue->receivedParityPackets = afterStats.received_parity_packets;

"""
    if code.count(replacement) == 0:
        if code.count(start_marker) != 1:
            raise RuntimeError("Unexpected Android accepted-packet statistics block")
        start = code.index(start_marker)
        end = code.index(end_marker, start)
        code = code[:start] + replacement + code[end:]
    path.write_text(code)
