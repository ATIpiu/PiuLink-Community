// This adapter owns the Moonlight globals. Rust determines worker and transport teardown order.
typedef struct {
    void (*notifyWorkers)(void);
    void (*shutdownTcp)(void);
    void (*worker)(uint32_t id, bool join);
    bool (*rfiEnabled)(void);
    void (*disconnectPeer)(void);
    void (*destroyHost)(void);
    void (*closeTcp)(void);
} PlAndroidControlStopOps;

extern void pl_android_control_stop(const PlAndroidControlStopOps* ops);

static void notifyControlWorkers(void) {
    stopping = true;
    LbqSignalQueueShutdown(&invalidReferenceFrameTuples);
    LbqSignalQueueShutdown(&frameFecStatusQueue);
    LbqSignalQueueDrain(&asyncCallbackQueue);
    PltSetEvent(&idrFrameRequiredEvent);
    LC_ASSERT(ConnectionInterrupted);
}

static void shutdownControlTcp(void) {
    if (ctlSock != INVALID_SOCKET) {
        shutdownTcpSocket(ctlSock);
    }
}

static void stopControlWorker(uint32_t id, bool join) {
    // Keep this mapping in sync with Worker in android_control_stop.rs.
    static PLT_THREAD* const workers[] = {
        &lossStatsThread, &requestIdrFrameThread, &controlReceiveThread,
        &asyncCallbackThread, &invalidateRefFramesThread
    };
    LC_ASSERT(id < sizeof(workers) / sizeof(workers[0]));
    if (join) {
        PltJoinThread(workers[id]);
    } else {
        PltInterruptThread(workers[id]);
    }
}

static void disconnectControlPeer(void) {
    if (peer != NULL) {
        gracefullyDisconnectEnetPeer(client, peer, CONTROL_STREAM_LINGER_TIMEOUT_SEC * 1000);
        peer = NULL;
    }
}

static void destroyControlHost(void) {
    if (client != NULL) {
        enet_host_destroy(client);
        client = NULL;
    }
}

static void closeControlTcp(void) {
    if (ctlSock != INVALID_SOCKET) {
        closeSocket(ctlSock);
        ctlSock = INVALID_SOCKET;
    }
}

int stopControlStream(void) {
    static const PlAndroidControlStopOps ops = {
        notifyControlWorkers, shutdownControlTcp, stopControlWorker,
        isReferenceFrameInvalidationEnabled, disconnectControlPeer, destroyControlHost, closeControlTcp
    };
    pl_android_control_stop(&ops);
    return 0;
}
