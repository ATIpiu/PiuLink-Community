#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

typedef struct { char *payload; int payloadLength; } RTSP_MESSAGE, *PRTSP_MESSAGE;
typedef struct { uint8_t *data; size_t dataLength; int number; } ENetPacket;
typedef struct { ENetPacket *packet; int type; } ENetEvent;
#define ENET_EVENT_TYPE_RECEIVE 3
#define ENET_PACKET_FLAG_RELIABLE 1
#define RTSP_RECEIVE_TIMEOUT_SEC 15
#define RTSP_ERROR_SUCCESS 0
#define LC_ASSERT(value) assert(value)
#define Limelog(...) printf(__VA_ARGS__)

static void *client, *peer;
static bool encryptedRtspEnabled;
static int failure, fail_step, creates, sends, reads, reply_sizes[2];

static uint32_t checksum(const uint8_t *bytes, size_t length) {
    uint32_t hash = 2166136261u;
    for (size_t i = 0; i < length; i++) hash = (hash ^ bytes[i]) * 16777619u;
    return hash;
}

static char *serializeRtspMessage(PRTSP_MESSAGE request, int *size) {
    assert(request->payload == NULL && request->payloadLength == 0);
    puts("serialize");
    if (failure == 1) return NULL;
    *size = 260;
    char *buffer = malloc(*size);
    assert(buffer);
    for (int index = 0; index < *size; index++) buffer[index] = (char)(index * 7 + 23);
    return buffer;
}
static int parseRtspMessage(PRTSP_MESSAGE response, char *bytes, int length) {
    printf("parse %d %u\n", length, checksum((const uint8_t *)bytes, length));
    return failure == 6 ? -1 : RTSP_ERROR_SUCCESS;
}

static ENetPacket *enet_packet_create(const void *bytes, size_t length, unsigned flags) {
    assert(flags == ENET_PACKET_FLAG_RELIABLE);
    printf("packet %d %zu %u\n", ++creates, length, checksum(bytes, length));
    if (failure == 2 && fail_step == creates) return NULL;
    ENetPacket *packet = calloc(1, sizeof(*packet));
    assert(packet);
    packet->number = creates;
    return packet;
}
static void enet_packet_destroy(ENetPacket *packet) {
    printf("destroy %d\n", packet->number);
    free(packet->data);
    free(packet);
}
static int enet_peer_send(void *target, int channel, ENetPacket *packet) {
    assert(target == peer && channel == 0);
    printf("send %d\n", ++sends);
    if (failure == 3 && fail_step == sends) return -1;
    free(packet); // A successful native queue owns the packet.
    return 0;
}
static void enet_host_flush(void *host) { assert(host == client); puts("flush"); }
static int LastSocketFail(void) { return 10054; }
static int serviceEnetHost(void *host, ENetEvent *event, unsigned timeout) {
    assert(host == client && timeout == 15000);
    printf("wait %d\n", ++reads);
    assert(reads <= 2);
    if (fail_step == reads && (failure == 4 || failure == 5)) {
        event->type = 1;
        return failure == 4 ? 0 : 1;
    }
    size_t length = (size_t)reply_sizes[reads - 1];
    ENetPacket *packet = calloc(1, sizeof(*packet));
    assert(packet);
    packet->number = 100 + reads;
    packet->dataLength = length;
    packet->data = malloc(length + 1);
    assert(packet->data);
    for (size_t i = 0; i < length; i++) packet->data[i] = (uint8_t)(i * 29 + reads);
    event->type = ENET_EVENT_TYPE_RECEIVE;
    event->packet = packet;
    return 1;
}

#ifdef PORTED
#include "client_rtsp_enet.inc"
#else
#include <string.h>
static void *extendBuffer(void *buffer, size_t size) { return realloc(buffer, size); }
#include "original.inc"
#endif

int main(int argc, char **argv) {
    if (argc != 8) return 2;
    failure = atoi(argv[1]);
    fail_step = atoi(argv[2]);
    bool expects_payload = atoi(argv[3]) != 0;
    bool request_has_payload = atoi(argv[4]) != 0;
    reply_sizes[0] = atoi(argv[5]);
    reply_sizes[1] = atoi(argv[6]);
    encryptedRtspEnabled = atoi(argv[7]) != 0;
    char data[] = "synthetic SDP body";
    RTSP_MESSAGE request = {request_has_payload ? data : NULL, request_has_payload ? sizeof(data) - 1 : 0};
    RTSP_MESSAGE response = {0};
    int error = 123;
    bool ok = transactRtspMessageEnet(&request, &response, expects_payload, &error);
    assert(request.payload == (request_has_payload ? data : NULL));
    assert(request.payloadLength == (request_has_payload ? sizeof(data) - 1 : 0));
    printf("result=%d error=%d\n", ok, error);
    return 0;
}
