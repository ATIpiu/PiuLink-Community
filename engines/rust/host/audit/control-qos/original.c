#include <stdbool.h>
#include <stdio.h>

enum {
    ENET_PEER_STATE_CONNECTING,
    ENET_PEER_STATE_ACKNOWLEDGING_CONNECT,
    ENET_PEER_STATE_CONNECTED,
    ENET_SOCKOPT_QOS,
};

struct host { bool *socket; };
struct peer { unsigned state, packetsLost; };

static void enet_socket_set_option(bool *enabled, int option, int value) {
    if (option == ENET_SOCKOPT_QOS)
        *enabled = value != 0;
}

static bool permits_qos(struct host *host, struct peer *currentPeer) {
    #include "fallback.inc"
    return *host->socket;
}

int main(int argc, char **argv) {
    if (argc != 2)
        return 2;
    bool enabled = true;
    struct host host = { &enabled };
    struct peer peer = { ENET_PEER_STATE_ACKNOWLEDGING_CONNECT, 0 };
    for (const char *event = argv[1]; *event; event++) {
        if (*event == 'A') {
            peer.state = ENET_PEER_STATE_CONNECTED;
        } else {
            printf("%d", permits_qos(&host, &peer));
            // Only a transmitted, unanswered verification can time out.
            if (*event == 'V')
                peer.packetsLost++;
        }
    }
    puts("");
}
