// Access the actual Android sender without exposing a QA entry point in the APK.
#include "ControlStream.c"
#include <arpa/inet.h>
#include <stdio.h>

static void require(bool ok, const char* step) {
    if (!ok) { fprintf(stderr, "failed: %s\n", step); exit(1); }
}

int main(void) {
    require(enet_initialize() == 0, "ENet initialize");
    struct sockaddr_in loopback = { .sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK) };
    ENetAddress address = { .addressLength = sizeof(loopback) };
    memcpy(&address.address, &loopback, sizeof(loopback));
    ENetHost* sink = enet_host_create(AF_INET, &address, 1, 2, 0, 0);
    client = enet_host_create(AF_INET, NULL, 1, 2, 0, 0);
    require(sink && client, "loopback hosts");
    require(enet_socket_get_address(sink->socket, &address) == 0, "receiver address");
    peer = enet_host_connect(client, &address, 2, 0);
    require(peer != NULL, "connect");
    ENetEvent event;
    bool connected = false;
    for (int i = 0; i < 500 && (!connected || peer->state != ENET_PEER_STATE_CONNECTED); ++i) {
        require(enet_host_service(client, &event, 1) >= 0, "connect client");
        int rc = enet_host_service(sink, &event, 1);
        require(rc >= 0, "connect receiver");
        if (rc && event.type == ENET_EVENT_TYPE_CONNECT) connected = true;
    }
    require(connected && peer->state == ENET_PEER_STATE_CONNECTED, "loopback handshake");
    PltCreateMutex(&enetMutex);
    AppVersionQuad[0] = 7;
    AppVersionQuad[3] = -1;
    encryptedControlStream = true;
    EncryptionFeaturesEnabled = SS_ENC_CONTROL_V2;
    for (int i = 0; i < 4; ++i) {
        uint8_t marker[] = {0x52, 0x75, 0x73, (uint8_t)i};
        // Exercise unreliable, reliable, out-of-range channel and batched sends.
        uint8_t channel = i == 2 ? 9 : 1;
        require(sendMessageEnet(0x0206, sizeof(marker), marker, channel,
            i == 0 ? 0 : ENET_PACKET_FLAG_RELIABLE, i == 3), "production send");
        if (i == 3) flushInputOnControlStream();
        bool received = false;
        for (int j = 0; j < 500 && !received; ++j) {
            require(enet_host_service(client, NULL, 0) >= 0, "send service");
            int rc = enet_host_service(sink, &event, 2);
            require(rc >= 0, "receive service");
            if (!rc || event.type != ENET_EVENT_TYPE_RECEIVE) continue;
            ENetPacket* packet = event.packet;
            require(event.channelID == (i == 2 ? 0 : 1), "channel");
            require(!!(packet->flags & ENET_PACKET_FLAG_RELIABLE) == (i != 0), "delivery flags");
            require(packet->dataLength == 28 + sizeof(marker), "record size");
            require(pl_control_record((uint8_t*)StreamConfig.remoteInputAesKey, 16, false, false,
                                      (uint32_t)i, packet->data, packet->dataLength), "authenticate");
            require(packet->data[24] == 6 && packet->data[25] == 2 &&
                    !memcmp(packet->data + 28, marker, sizeof(marker)), "payload");
            enet_packet_destroy(packet);
            received = true;
        }
        require(received, "receive timeout");
    }
    PltDeleteMutex(&enetMutex);
    enet_host_destroy(client);
    enet_host_destroy(sink);
    enet_deinitialize();
    puts("4/4 production ENet control records delivered and authenticated on loopback");
    return 0;
}
