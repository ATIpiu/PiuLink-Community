#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>

enum { ENET_PACKET_FLAG_RELIABLE = 1, ENET_PEER_STATE_CONNECTED = 5,
       ENET_PEER_PACKET_LOSS_SCALE = 65536 };
typedef struct { int tag; } ENetPacket;
static struct { unsigned state, roundTripTime, packetLoss; } remote = {5, 15, 0};
static int client, enetMutex, calls, event, trigger;
static bool locked = true, sent;
static volatile bool packetFreed;
#define peer (&remote)
#define Limelog(...) puts("slow")

static void check(bool valid) { if (!valid) abort(); }
static int enet_host_service(int host, void* unused, int timeout) {
    check(locked && host == client && !unused && timeout == 0);
    printf("service %d\n", ++calls);
    if (calls == trigger) {
        if (event == 1) sent = true;
        if (event == 2) packetFreed = true;
        if (event == 3) peer->state = 0;
        if (event == 4) return -1;
    }
    return 0;
}
static bool isPacketSentWaitingForAck(ENetPacket* packet) {
    check(locked && !packetFreed && packet && packet->tag == 3);
    printf("sent %d\n", sent);
    return sent;
}
static void PltUnlockMutex(int* m) { check(m == &enetMutex && locked); locked = false; puts("unlock"); }
static void PltSleepMs(int n) { check(!locked && n == 1); puts("sleep"); if (event == 5 && calls == trigger) packetFreed = true; }
static void PltLockMutex(int* m) { check(m == &enetMutex && !locked); locked = true; puts("lock"); }

#ifdef CANDIDATE
#include "piulink_android_control_send.inc"
#endif
int main(int argc, char** argv) {
    if (argc != 6) return 1;
    int flags = atoi(argv[1]);
    bool moreData = atoi(argv[2]) != 0, packetQueued = atoi(argv[3]) != 0;
    event = atoi(argv[4]); trigger = atoi(argv[5]);
    ENetPacket data = {3};
    ENetPacket* enetPacket = &data;
    int err = packetQueued ? 0 : -1;
#include "service-block.inc"
    check(locked);
    printf("result %d freed %d\n", err, packetFreed);
    return 0;
}
