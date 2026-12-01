from pathlib import Path
import shutil


def integrate(native):
    wire = Path(__file__).resolve().parents[1] / "wire"
    shutil.copy2(wire / "android_video_lifecycle.h", native / "piulink_android_video_lifecycle.h")
    path = native / "VideoStream.c"
    code = path.read_text()
    anchor = '#include "Limelight-internal.h"'
    if code.count(anchor) != 1:
        raise RuntimeError("Unexpected VideoStream include layout")
    if '#include "piulink_android_video_lifecycle.h"' not in code:
        code = code.replace(anchor, anchor + '\n#include "piulink_android_video_lifecycle.h"')

    start = code.index("// Terminate the video stream\nvoid stopVideoStream(void) {")
    end = len(code)
    replacement = r'''typedef struct {
    void *rendererContext;
    int drFlags;
} PlVideoLifecycleContext;

static int32_t runVideoLifecycleStep(void *opaque, int32_t stage) {
    PlVideoLifecycleContext *ctx = (PlVideoLifecycleContext *)opaque;
    switch (stage) {
    case PL_VIDEO_RESET_FIRST_FRAME:
        firstFrameSocket = INVALID_SOCKET;
        return 0;
    case PL_VIDEO_SETUP_RENDERER:
        LC_ASSERT(NegotiatedVideoFormat != 0);
        return VideoCallbacks.setup(NegotiatedVideoFormat, StreamConfig.width,
                                    StreamConfig.height, StreamConfig.fps,
                                    ctx->rendererContext, ctx->drFlags);
    case PL_VIDEO_BIND_RTP:
        rtpSocket = bindUdpSocket(RemoteAddr.ss_family, &LocalAddr, AddrLen,
                                  RTP_RECV_PACKETS_BUFFERED *
                                      (StreamConfig.packetSize + MAX_RTP_HEADER_SIZE),
                                  SOCK_QOS_TYPE_VIDEO);
        return rtpSocket == INVALID_SOCKET ? 1 : 0;
    case PL_VIDEO_START_CALLBACK:
        VideoCallbacks.start();
        return 0;
    case PL_VIDEO_START_RECEIVE:
        return PltCreateThread("VideoRecv", VideoReceiveThreadProc, NULL, &receiveThread);
    case PL_VIDEO_NEEDS_DECODER:
        return (VideoCallbacks.capabilities &
                (CAPABILITY_DIRECT_SUBMIT | CAPABILITY_PULL_RENDERER)) == 0;
    case PL_VIDEO_START_DECODER:
        return PltCreateThread("VideoDec", VideoDecoderThreadProc, NULL, &decoderThread);
    case PL_VIDEO_IS_GEN3:
        return AppVersionQuad[0] == 3;
    case PL_VIDEO_CONNECT_FIRST_FRAME:
        firstFrameSocket = connectTcpSocket(&RemoteAddr, AddrLen,
                                            FIRST_FRAME_PORT, FIRST_FRAME_TIMEOUT_SEC);
        return firstFrameSocket == INVALID_SOCKET ? 1 : 0;
    case PL_VIDEO_START_PING:
        return PltCreateThread("VideoPing", VideoPingThreadProc, NULL, &udpPingThread);
    case PL_VIDEO_STOP_CALLBACK:
        VideoCallbacks.stop();
        return 0;
    case PL_VIDEO_STOP_DEPACKETIZER:
        stopVideoDepacketizer();
        return 0;
    case PL_VIDEO_INTERRUPT_PING:
        PltInterruptThread(&udpPingThread);
        return 0;
    case PL_VIDEO_INTERRUPT_RECEIVE:
        PltInterruptThread(&receiveThread);
        return 0;
    case PL_VIDEO_INTERRUPT_DECODER:
        PltInterruptThread(&decoderThread);
        return 0;
    case PL_VIDEO_SHUTDOWN_FIRST_FRAME:
        if (firstFrameSocket != INVALID_SOCKET) shutdownTcpSocket(firstFrameSocket);
        return 0;
    case PL_VIDEO_JOIN_PING:
        PltJoinThread(&udpPingThread);
        return 0;
    case PL_VIDEO_JOIN_RECEIVE:
        PltJoinThread(&receiveThread);
        return 0;
    case PL_VIDEO_JOIN_DECODER:
        PltJoinThread(&decoderThread);
        return 0;
    case PL_VIDEO_CLOSE_FIRST_FRAME:
        if (firstFrameSocket != INVALID_SOCKET) {
            closeSocket(firstFrameSocket);
            firstFrameSocket = INVALID_SOCKET;
        }
        return 0;
    case PL_VIDEO_CLOSE_RTP:
        if (rtpSocket != INVALID_SOCKET) {
            closeSocket(rtpSocket);
            rtpSocket = INVALID_SOCKET;
        }
        return 0;
    case PL_VIDEO_CLEANUP_RENDERER:
        VideoCallbacks.cleanup();
        return 0;
    case PL_VIDEO_GET_SOCKET_ERROR:
        return LastSocketError();
    default:
        LC_ASSERT(false);
        return -1;
    }
}

void stopVideoStream(void) {
    if (!pl_media_seen(true)) {
        Limelog("No video traffic was ever received from the host!\n");
    }
    pl_video_stream_stop(NULL, runVideoLifecycleStep);
}

int startVideoStream(void* rendererContext, int drFlags) {
    PlVideoLifecycleContext ctx = {rendererContext, drFlags};
    int err = pl_video_stream_start(&ctx, runVideoLifecycleStep);
    if (err != 0) return err;
    if (AppVersionQuad[0] == 3) {
        err = readFirstFrame();
        if (err != 0) {
            stopVideoStream();
            return err;
        }
    }
    return 0;
}
'''
    code = code[:start] + replacement
    path.write_text(code)
