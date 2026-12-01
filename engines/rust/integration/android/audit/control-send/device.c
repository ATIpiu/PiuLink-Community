// Access the actual Android sender without exposing a QA entry point in the APK.
#include "ControlStream.c"
#include <arpa/inet.h>
#include <stdio.h>

static void require(bool ok, const char* step) {
    if (!ok) { fprintf(stderr, "failed: %s\n", step); exit(1); }
}

static ENetEvent wait_event(ENetHost* host, ENetEventType type, ENetHost* local_sender) {
    ENetEvent event;
    uint32_t start = enet_time_get();
    while (enet_time_get() - start < 10000) {
        if (local_sender) require(enet_host_service(local_sender, NULL, 0) >= 0, "send service");
        int rc = enet_host_service(host, &event, 2);
        require(rc >= 0, "receive service");
        if (rc && event.type == type) return event;
        if (rc && event.type == ENET_EVENT_TYPE_RECEIVE) enet_packet_destroy(event.packet);
        require(!rc || event.type != ENET_EVENT_TYPE_DISCONNECT, "premature disconnect");
    }
    fprintf(stderr, "timeout waiting for ENet event %d\n", type);
    exit(1);
}

int main(int argc, char** argv) {
    bool local = argc == 1;
    require(local || (argc == 5 && (!strcmp(argv[1], "send") || !strcmp(argv[1], "receive"))),
            "usage: [send|receive tablet-ip port 32-hex-digit-test-key]");
    bool send = local || !strcmp(argv[1], "send"), receive = local || !send;
    require(enet_initialize() == 0, "ENet initialize");
    struct sockaddr_in loopback = { .sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK) };
    uint32_t cookie = 0;
    if (!local) {
        int port = atoi(argv[3]);
        require(port > 1023 && port <= 65535 && inet_pton(AF_INET, argv[2], &loopback.sin_addr) == 1,
                "QA peer address");
        loopback.sin_port = htons((uint16_t)port);
        require(strlen(argv[4]) == 32 && strspn(argv[4], "0123456789abcdef") == 32, "ephemeral test key");
        for (int i = 0; i < 16; ++i) {
            unsigned byte;
            require(sscanf(argv[4] + 2*i, "%2x", &byte) == 1, "key octet");
            StreamConfig.remoteInputAesKey[i] = (char)byte;
        }
        memcpy(&cookie, StreamConfig.remoteInputAesKey, sizeof(cookie));
    }
    ENetAddress address = { .addressLength = sizeof(loopback) };
    memcpy(&address.address, &loopback, sizeof(loopback));
    ENetHost* sink = NULL;
    if (receive) {
        sink = enet_host_create(AF_INET, local ? &address : NULL, 1, 2, 0, 0);
        require(sink != NULL, "receiver socket");
    }
    if (send) {
        client = enet_host_create(AF_INET, local ? NULL : &address, 1, 2, 0, 0);
        require(client != NULL, "sender socket");
    }
    if (local) {
        require(enet_socket_get_address(sink->socket, &address) == 0, "receiver address");
        peer = enet_host_connect(client, &address, 2, cookie);
        require(peer != NULL, "connect");
        bool connected = false;
        uint32_t start = enet_time_get();
        while ((!connected || peer->state != ENET_PEER_STATE_CONNECTED) &&
               enet_time_get() - start < 10000) {
            ENetEvent event;
            require(enet_host_service(client, &event, 1) >= 0, "local client handshake");
            int rc = enet_host_service(sink, &event, 1);
            require(rc >= 0, "local receiver handshake");
            if (rc && event.type == ENET_EVENT_TYPE_CONNECT) connected = true;
        }
        require(connected && peer->state == ENET_PEER_STATE_CONNECTED, "local handshake");
    } else if (send) {
        puts("ready"); fflush(stdout);
        ENetEvent connection = wait_event(client, ENET_EVENT_TYPE_CONNECT, NULL);
        require(connection.data == cookie, "QA peer identity");
        peer = connection.peer;
    } else {
        require(enet_host_connect(sink, &address, 2, cookie) != NULL, "dial sender");
        wait_event(sink, ENET_EVENT_TYPE_CONNECT, NULL);
    }
    PltCreateMutex(&enetMutex);
    AppVersionQuad[0] = 7;
    AppVersionQuad[3] = -1;
    encryptedControlStream = true;
    EncryptionFeaturesEnabled = SS_ENC_CONTROL_V2;
    for (int i = 0; i < 4; ++i) {
        uint8_t marker[] = {0x52, 0x75, 0x73, (uint8_t)i};
        // Exercise unreliable, reliable, out-of-range channel and batched sends.
        if (send) {
            uint8_t channel = i == 2 ? 9 : 1;
            require(sendMessageEnet(0x0206, sizeof(marker), marker, channel,
                i == 0 ? 0 : ENET_PACKET_FLAG_RELIABLE, i == 3), "production send");
            if (i == 3) flushInputOnControlStream();
        }
        if (receive) {
            ENetEvent event = wait_event(sink, ENET_EVENT_TYPE_RECEIVE, local ? client : NULL);
            ENetPacket* packet = event.packet;
            require(event.channelID == (i == 2 ? 0 : 1), "channel");
            require(!!(packet->flags & ENET_PACKET_FLAG_RELIABLE) == (i != 0), "delivery flags");
            require(packet->dataLength == 28 + sizeof(marker), "record size");
            uint32_t sequence;
            memcpy(&sequence, packet->data + 4, sizeof(sequence));
            require(LE32(sequence) == (uint32_t)i, "record sequence");
            require(pl_control_record((uint8_t*)StreamConfig.remoteInputAesKey, 16, false, false,
                                      (uint32_t)i, packet->data, packet->dataLength), "authenticate");
            require(packet->data[24] == 6 && packet->data[25] == 2 &&
                    !memcmp(packet->data + 28, marker, sizeof(marker)), "payload");
            enet_packet_destroy(packet);
            if (!local) {
                ENetPacket* ack = enet_packet_create(marker, sizeof(marker), ENET_PACKET_FLAG_RELIABLE);
                require(ack && !enet_peer_send(event.peer, 0, ack), "acknowledge marker");
                enet_host_flush(sink);
            }
        }
        if (send && !local) {
            ENetEvent ack = wait_event(client, ENET_EVENT_TYPE_RECEIVE, NULL);
            require(ack.packet->dataLength == sizeof(marker) &&
                    !memcmp(ack.packet->data, marker, sizeof(marker)), "receiver confirmation");
            enet_packet_destroy(ack.packet);
        }
    }
    PltDeleteMutex(&enetMutex);
    if (client) enet_host_destroy(client);
    if (sink) enet_host_destroy(sink);
    enet_deinitialize();
    puts(local ? "4/4 production ENet control records delivered and authenticated on loopback" :
                 "4/4 production ENet control records delivered and authenticated over LAN");
    return 0;
}
