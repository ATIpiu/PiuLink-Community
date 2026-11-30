#include "piulink_media.h"
#include "Limelight-internal.h"
#include "piulink_android_video_lifecycle.h"

#define FIRST_FRAME_MAX 1500
#define FIRST_FRAME_TIMEOUT_SEC 10

#define FIRST_FRAME_PORT 47996

static RTP_VIDEO_QUEUE rtpQueue;

static SOCKET rtpSocket = INVALID_SOCKET;
static SOCKET firstFrameSocket = INVALID_SOCKET;

static PPLT_CRYPTO_CONTEXT decryptionCtx;

static PLT_THREAD udpPingThread;
static PLT_THREAD receiveThread;
static PLT_THREAD decoderThread;


// We can't request an IDR frame until the depacketizer knows
// that a packet was lost. This timeout bounds the time that
// the RTP queue will wait for missing/reordered packets.
#define RTP_QUEUE_DELAY 10

// This is the desired number of video packets that can be
// stored in the socket's receive buffer. 2048 is chosen
// because it should be large enough for all reasonable
// frame sizes (probably 2 or 3 frames) without using too
// much kernel memory with larger packet sizes. It also
// can smooth over transient pauses in network traffic
// and subsequent packet/frame bursts that follow.
#define RTP_RECV_PACKETS_BUFFERED 2048

// Initialize the video stream
void initializeVideoStream(void) {
    initializeVideoDepacketizer(StreamConfig.packetSize);
    RtpvInitializeQueue(&rtpQueue);
    decryptionCtx = PltCreateCryptoContext();
    pl_media_reset(true);
}

// Clean up the video stream
void destroyVideoStream(void) {
    PltDestroyCryptoContext(decryptionCtx);
    destroyVideoDepacketizer();
    RtpvCleanupQueue(&rtpQueue);
}

// UDP Ping proc
static bool pingInterrupted(void) { return PltIsThreadInterrupted(&udpPingThread); }
static void sleepForNextPing(uint32_t ms) { PltSleepMsInterruptible(&udpPingThread, (int)ms); }
static void VideoPingThreadProc(void* context) {
    LC_SOCKADDR peer;
    memcpy(&peer, &RemoteAddr, sizeof(peer));
    SET_PORT(&peer, VideoPortNumber);
    pl_media_ping_timed(rtpSocket, &peer, AddrLen, (const uint8_t*)VideoPingPayload.payload, true, pingInterrupted, sleepForNextPing);
}

// Receive thread proc
static bool rxInterrupted(void) { return PltIsThreadInterrupted(&receiveThread); }
static uint32_t currentRustFrame(void) { return RtpvGetCurrentFrameNumber(&rtpQueue); }
static bool queueRustVideo(uint8_t* data, int size, uint8_t* entry) {
    return RtpvAddPacket(&rtpQueue, (PRTP_PACKET)data, size, (PRTPV_QUEUE_ENTRY)entry) == RTPF_RET_QUEUED;
}
static void VideoReceiveThreadProc(void* context) {
    const PlVideoBackend ops = {rxInterrupted, currentRustFrame, queueRustVideo};
    int err = pl_receive_video(rtpSocket, StreamConfig.packetSize + MAX_RTP_HEADER_SIZE, sizeof(RTPV_QUEUE_ENTRY),
                               (EncryptionFeaturesEnabled & SS_ENC_VIDEO) ? (const uint8_t*)StreamConfig.remoteInputAesKey : NULL,
                               setNonFatalRecvTimeoutMs(rtpSocket, UDP_RECV_POLL_TIMEOUT_MS) < 0, &ops);
    if (err) ListenerCallbacks.connectionTerminated(err);
}


void notifyKeyFrameReceived(void) {
    // Remember that we got a full frame successfully
    pl_media_keyframe();
}

// Decoder thread proc
static void VideoDecoderThreadProc(void* context) {
    while (!PltIsThreadInterrupted(&decoderThread)) {
        VIDEO_FRAME_HANDLE frameHandle;
        PDECODE_UNIT decodeUnit;

        if (!LiWaitForNextVideoFrame(&frameHandle, &decodeUnit)) {
            return;
        }

        LiCompleteVideoFrame(frameHandle, VideoCallbacks.submitDecodeUnit(decodeUnit));
    }
}

// Read the first frame of the video stream
int readFirstFrame(void) {
    // All that matters is that we close this socket.
    // This starts the flow of video on Gen 3 servers.

    closeSocket(firstFrameSocket);
    firstFrameSocket = INVALID_SOCKET;

    return 0;
}

typedef struct {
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
