#include <enet/enet.h>
#include <windows.h>
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct { char *payload; int payloadLength; } RTSP_MESSAGE, *PRTSP_MESSAGE;
#define RTSP_RECEIVE_TIMEOUT_SEC 15
#define RTSP_ERROR_SUCCESS 0
#define LC_ASSERT(value) assert(value)
#define Limelog(...) printf(__VA_ARGS__)

static const char request_header[] = "DESCRIBE rtsp://127.0.0.1 RTSP/1.0\r\nCSeq: 1\r\n\r\n";
static char request_body[3321], reply_body[4609], reply_header[160];
static ENetHost *client, *server;
static ENetPeer *peer;
static bool encryptedRtspEnabled;
static int received_requests, wanted_requests, parses;
static bool wants_reply_body, disconnect_before_body;

static char *serializeRtspMessage(PRTSP_MESSAGE request, int *len) {
    assert(request->payload == NULL && request->payloadLength == 0);
    *len = (int)sizeof(request_header) - 1;
    char *buffer = malloc(*len);
    assert(buffer);
    memcpy(buffer, request_header, *len);
    return buffer;
}
static int parseRtspMessage(PRTSP_MESSAGE response, char *bytes, int length) {
    (void)response;
    parses++;
    size_t header_len = strlen(reply_header);
    size_t body_len = wants_reply_body ? sizeof(reply_body) : 0;
    assert((size_t)length == header_len + body_len);
    assert(memcmp(bytes, reply_header, header_len) == 0);
    assert(!body_len || memcmp(bytes + header_len, reply_body, body_len) == 0);
    return RTSP_ERROR_SUCCESS;
}

static int LastSocketFail(void) { return WSAGetLastError(); }

static void send_reliable(ENetPeer *target, const void *bytes, size_t length) {
    ENetPacket *packet = enet_packet_create(bytes, length, ENET_PACKET_FLAG_RELIABLE);
    assert(packet && enet_peer_send(target, 0, packet) == 0);
}

static int serviceEnetHost(ENetHost *host, ENetEvent *event, enet_uint32 timeout) {
    ULONGLONG deadline = GetTickCount64() + timeout;
    while (GetTickCount64() < deadline) {
        ENetEvent at_server;
        int status = enet_host_service(server, &at_server, 1);
        assert(status >= 0);
        if (status > 0 && at_server.type == ENET_EVENT_TYPE_RECEIVE) {
            assert(at_server.channelID == 0 && received_requests < wanted_requests);
            const char *expected = received_requests == 0 ? request_header : request_body;
            size_t size = received_requests == 0 ? sizeof(request_header) - 1 : sizeof(request_body);
            assert(at_server.packet->dataLength == size && memcmp(at_server.packet->data, expected, size) == 0);
            enet_packet_destroy(at_server.packet);
            if (++received_requests == wanted_requests) {
                send_reliable(at_server.peer, reply_header, strlen(reply_header));
                if (disconnect_before_body) enet_peer_disconnect_later(at_server.peer, 0);
                else if (wants_reply_body) send_reliable(at_server.peer, reply_body, sizeof(reply_body));
                enet_host_flush(server);
            }
        }
        status = enet_host_service(host, event, 1);
        if (status != 0) return status;
    }
    return 0;
}

#ifdef PORTED
#include "client_rtsp_enet.inc"
#else
static void *extendBuffer(void *buffer, size_t size) { return realloc(buffer, size); }
#include "original.inc"
#endif

static ENetAddress address_for(int family) {
    ENetAddress address = {0};
    if (family == AF_INET) {
        struct sockaddr_in loopback = {0};
        loopback.sin_family = AF_INET;
        loopback.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        assert(enet_address_set_address(&address, (struct sockaddr *)&loopback, sizeof(loopback)) == 0);
    } else {
        struct sockaddr_in6 loopback = {0};
        loopback.sin6_family = AF_INET6;
        assert(InetPtonA(AF_INET6, "::1", &loopback.sin6_addr) == 1);
        assert(enet_address_set_address(&address, (struct sockaddr *)&loopback, sizeof(loopback)) == 0);
    }
    return address;
}

static void exercise(int family, bool sends_body, bool expects_body, bool disconnect) {
    wants_reply_body = expects_body;
    disconnect_before_body = disconnect;
    wanted_requests = sends_body ? 2 : 1;
    received_requests = parses = 0;
    snprintf(reply_header, sizeof(reply_header), "RTSP/1.0 200 OK\r\nCSeq: 1\r\nContent-Length: %zu\r\n\r\n",
             expects_body ? sizeof(reply_body) : 0);

    ENetAddress address = address_for(family);
    server = enet_host_create(family, &address, 1, 1, 0, 0);
    assert(server && enet_socket_get_address(server->socket, &address) == 0);
    // Bind the client to the same loopback interface on its own ephemeral port.
    ENetAddress client_address = address_for(family);
    client = enet_host_create(family, &client_address, 1, 1, 0, 0);
    assert(client);
    peer = enet_host_connect(client, &address, 1, 0);
    assert(peer);
    ENetEvent event;
    assert(serviceEnetHost(client, &event, 4000) > 0 && event.type == ENET_EVENT_TYPE_CONNECT);
    assert(!sends_body || sizeof(request_body) > peer->mtu);
    assert(!expects_body || sizeof(reply_body) > peer->mtu);
    enet_host_flush(client);

    RTSP_MESSAGE request = {sends_body ? request_body : NULL, sends_body ? sizeof(request_body) : 0};
    RTSP_MESSAGE response = {0};
    int error;
    bool success = transactRtspMessageEnet(&request, &response, expects_body, &error);
    assert(success == !disconnect && error == -1);
    assert(received_requests == wanted_requests && parses == (disconnect ? 0 : 1));
    assert(request.payload == (sends_body ? request_body : NULL));
    if (success) enet_peer_disconnect_now(peer, 0);
    enet_host_destroy(client);
    enet_host_destroy(server);
    printf("IPv%d loopback request-payload=%d response-payload=%d disconnect=%d success=%d\n",
           family == AF_INET ? 4 : 6, sends_body, expects_body, disconnect, success);
}

int main(void) {
    assert(enet_initialize() == 0);
    for (size_t index = 0; index < sizeof(request_body); index++) request_body[index] = (char)(index * 19);
    for (size_t index = 0; index < sizeof(reply_body); index++) reply_body[index] = (char)(index * 37);
    const int families[] = {AF_INET, AF_INET6};
    for (size_t i = 0; i < sizeof(families) / sizeof(families[0]); i++) {
        exercise(families[i], false, false, false);
        exercise(families[i], true, true, false);
        exercise(families[i], true, true, true);
        exercise(families[i], true, true, false);
    }
    enet_deinitialize();
    return 0;
}
