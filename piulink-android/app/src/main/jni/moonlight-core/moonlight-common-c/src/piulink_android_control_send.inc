typedef struct {
    ENetPacket* packet;
    volatile bool* freed;
} ControlSendPacket;

typedef struct {
    int (*service)(void);
    bool (*pending)(void*);
    void (*yield_one_ms)(void);
    void (*report_slow)(void);
} ControlSendOps;

extern int pl_android_control_service_send(const ControlSendOps*, void*, bool);

static int serviceControlHost(void) {
    return enet_host_service(client, NULL, 0);
}

static bool controlSendPending(void* context) {
    ControlSendPacket* send = context;
    return peer->state == ENET_PEER_STATE_CONNECTED && !*send->freed &&
           !isPacketSentWaitingForAck(send->packet);
}

static void yieldControlSender(void) {
    PltUnlockMutex(&enetMutex);
    PltSleepMs(1);
    PltLockMutex(&enetMutex);
}

static void reportSlowControlSend(void) {
    Limelog("Control message took over 10 ms to send (net latency: %u ms | packet loss: %f%%)\n",
            peer->roundTripTime, peer->packetLoss / (float)ENET_PEER_PACKET_LOSS_SCALE);
}

static const ControlSendOps controlSendOps = {
    serviceControlHost, controlSendPending, yieldControlSender, reportSlowControlSend
};
