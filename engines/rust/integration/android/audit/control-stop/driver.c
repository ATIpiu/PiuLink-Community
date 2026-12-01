#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include "timeout.inc"

#define LC_ASSERT(x) assert(x)
#define INVALID_SOCKET (-1)
typedef int PLT_THREAD;
static PLT_THREAD lossStatsThread = 1, requestIdrFrameThread = 2, controlReceiveThread = 3;
static PLT_THREAD asyncCallbackThread = 4, invalidateRefFramesThread = 5;
static int invalidReferenceFrameTuples = 6, frameFecStatusQueue = 7, asyncCallbackQueue = 8;
static int idrFrameRequiredEvent = 9, ctlSock = INVALID_SOCKET;
static bool stopping, rfi, flipRfiAtJoin;
static const bool ConnectionInterrupted = true;
static int hostObject = 10, peerObject = 11;
static int *client, *peer;

static void LbqSignalQueueShutdown(int* id) { printf("shutdown-queue %d stop=%d\n", *id, stopping); }
static void LbqSignalQueueDrain(int* id) { printf("drain %d\n", *id); }
static void PltSetEvent(int* id) { printf("set %d\n", *id); }
static void shutdownTcpSocket(int socket) { printf("shutdown-tcp %d\n", socket); }
static void PltInterruptThread(PLT_THREAD* id) { printf("interrupt %d\n", *id); }
static void PltJoinThread(PLT_THREAD* id) {
    printf("join %d\n", *id);
    if (flipRfiAtJoin && id == &asyncCallbackThread) rfi = !rfi;
}
static bool isReferenceFrameInvalidationEnabled(void) { printf("rfi %d\n", rfi); return rfi; }
static void gracefullyDisconnectEnetPeer(int* host, int* remote, int timeout) {
    printf("disconnect %d %d %d\n", *host, *remote, timeout);
}
static void enet_host_destroy(int* host) { printf("destroy %d peer-cleared=%d\n", *host, peer == NULL); }
static void closeSocket(int socket) { printf("close %d host-cleared=%d\n", socket, client == NULL); }

#ifdef RUST_STOP
#include "piulink_android_control_stop.inc"
#else
#include "original.inc"
#endif

int main(int argc, char** argv) {
    if (argc != 5) return 1;
    int enet = atoi(argv[1]);
    client = enet >= 1 ? &hostObject : NULL;
    peer = enet >= 2 ? &peerObject : NULL;
    ctlSock = atoi(argv[2]) ? 12 : INVALID_SOCKET;
    rfi = atoi(argv[3]) != 0;
    flipRfiAtJoin = atoi(argv[4]) != 0;
    int status = stopControlStream();
    printf("result %d socket %d host %d peer %d stopped %d\n", status, ctlSock, client != NULL, peer != NULL, stopping);
    return 0;
}
