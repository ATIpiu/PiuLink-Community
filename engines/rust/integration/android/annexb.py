"""Bind the Android frame header and shared NAL adapter."""
from nal_adapter import convert_payload

def integrate_nal(native):
    source = native / "VideoDepacketizer.c"
    code = convert_payload(source.read_text())
    def section(start, end, new):
        nonlocal code
        if code.count(start) != 1 or code.count(end) != 1:
            raise RuntimeError("Unexpected Moonlight depacketizer: " + start)
        a = code.index(start)
        code = code[:a] + new + code[code.index(end, a):]
    # The control callbacks still run on Moonlight's receive thread.
    anchor = "        // Parse the frame type from the header"
    assert code.count(anchor) == 1
    code = code.replace(anchor, """        PlFrameHeader header;
        if (!pl_read_header((const uint8_t*)currentPos.data + currentPos.offset, currentPos.length,
                            AppVersionQuad, &header)) {
            decodingFrame = false;
            nextFrameNumber = frameIndex + 1;
            dropFrameState();
            if (waitingForIdrFrame) LiRequestIdrFrame();
            else connectionDetectedFrameLoss(startFrameNumber, frameIndex);
            return;
        }""")
    code = code.replace("currentPos.data[currentPos.offset + 3]", "header.kind")
    section("        // Sunshine can provide host processing latency", "        // We only parse H.264 and HEVC at the NALU level", """        if (IS_SUNSHINE() && currentPos.length >= 3) frameHostProcessingLatency = header.latency;
        if (!(NegotiatedVideoFormat & (VIDEO_FORMAT_MASK_H264 | VIDEO_FORMAT_MASK_H265)) && currentPos.length >= 6)
            lastPacketPayloadLength = header.tail;
        frameHeaderSize = header.size;
        currentPos.offset += frameHeaderSize;
        currentPos.length -= frameHeaderSize;

""")
    source.write_text('#include "piulink_fec.h"\n' + code)
