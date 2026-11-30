"""Move the Windows VideoStream first-packet/frame deadline decisions to Rust."""


def once(text, old, new):
    count = text.count(old)
    if count != 1:
        raise ValueError(f"Unsupported VideoStream source anchor ({count} matches): {old[:72]!r}")
    return text.replace(old, new)


def video_receive(text):
    text = once(text, '#include "Limelight-internal.h"',
                '#include "Limelight-internal.h"\n#include "piulink_video_receive.h"')
    text = once(text, "static bool receivedDataFromPeer;\nstatic uint64_t firstDataTimeMs;\nstatic bool receivedFullFrame;",
                "static VideoReceiveState* videoReceiveState;")
    text = once(text, "    receivedDataFromPeer = false;\n    firstDataTimeMs = 0;\n    receivedFullFrame = false;",
                "    videoReceiveState = pl_video_receive_state_new(FIRST_FRAME_TIMEOUT_SEC * 1000);")
    text = once(text, "void destroyVideoStream(void) {\n    PltDestroyCryptoContext(decryptionCtx);",
                "void destroyVideoStream(void) {\n    // Stop/join the stream workers before releasing their policy state.\n    pl_video_receive_state_free(videoReceiveState);\n    videoReceiveState = NULL;\n    PltDestroyCryptoContext(decryptionCtx);")
    text = once(text, "    int waitingForVideoMs;\n", "    bool waitingForFirstVideoPacket = true;\n")
    text = once(text, "    waitingForVideoMs = 0;\n", "")
    text = once(text, """            if (!receivedDataFromPeer) {
                // If we wait many seconds without ever receiving a video packet,
                // assume something is broken and terminate the connection.
                waitingForVideoMs += UDP_RECV_POLL_TIMEOUT_MS;
                if (waitingForVideoMs >= FIRST_FRAME_TIMEOUT_SEC * 1000) {
                    Limelog("Terminating connection due to lack of video traffic\\n");
                    ListenerCallbacks.connectionTerminated(ML_ERROR_NO_VIDEO_TRAFFIC);
                    break;
                }
            }""", """            if (pl_video_receive_poll_timeout(videoReceiveState, UDP_RECV_POLL_TIMEOUT_MS)) {
                Limelog("Terminating connection due to lack of video traffic\\n");
                ListenerCallbacks.connectionTerminated(ML_ERROR_NO_VIDEO_TRAFFIC);
                break;
            }""")
    text = once(text, """        if (!receivedDataFromPeer) {
            receivedDataFromPeer = true;
            Limelog("Received first video packet after %d ms\\n", waitingForVideoMs);

            firstDataTimeMs = PltGetMillis();
        }""", """        if (waitingForFirstVideoPacket) {
            const int32_t waitingForVideoMs = pl_video_receive_first_packet(videoReceiveState, PltGetMillis());
            if (waitingForVideoMs >= 0) {
                waitingForFirstVideoPacket = false;
                Limelog("Received first video packet after %d ms\\n", waitingForVideoMs);
            }
        }""")
    text = once(text, """        if (!receivedFullFrame) {
            uint64_t now = PltGetMillis();

            if (now - firstDataTimeMs >= FIRST_FRAME_TIMEOUT_SEC * 1000) {
                Limelog("Terminating connection due to lack of a successful video frame\\n");
                ListenerCallbacks.connectionTerminated(ML_ERROR_NO_VIDEO_FRAME);
                break;
            }
        }""", """        if (pl_video_receive_no_frame_expired(videoReceiveState, PltGetMillis)) {
            Limelog("Terminating connection due to lack of a successful video frame\\n");
            ListenerCallbacks.connectionTerminated(ML_ERROR_NO_VIDEO_FRAME);
            break;
        }""")
    text = once(text, "void notifyKeyFrameReceived(void) {\n    // Remember that we got a full frame successfully\n    receivedFullFrame = true;",
                "void notifyKeyFrameReceived(void) {\n    // Remember that we got a full frame successfully\n    pl_video_receive_frame_complete(videoReceiveState);")
    text = once(text, "void stopVideoStream(void) {\n    if (!receivedDataFromPeer) {",
                "void stopVideoStream(void) {\n    if (!pl_video_receive_has_first_packet(videoReceiveState)) {")
    return text
