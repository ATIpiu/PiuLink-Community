#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef uintptr_t SOCKET;
typedef int SOCK_RET;
typedef int SOCKADDR_LEN;
typedef struct { int unused; } *PRTSP_MESSAGE;

struct sockaddr { unsigned short sa_family; };
struct sockaddr_storage { unsigned short ss_family; };
struct pollfd { SOCKET fd; short events; short revents; };

#define INVALID_SOCKET UINTPTR_MAX
#define SOCKET_ERROR (-1)
#undef ECONNREFUSED
#undef ETIMEDOUT
#define ECONNREFUSED 10061
#define ETIMEDOUT 10060
#define POLLIN 0x100
#define RTSP_CONNECT_TIMEOUT_SEC 10
#define RTSP_RECEIVE_TIMEOUT_SEC 15
#define RTSP_RETRY_DELAY_MS 500
#define TCPv4_MSS 536
#define LC_ASSERT(condition) assert(condition)
#define Limelog(...) ((void)0)

static const SOCKET fixed_socket = (SOCKET)0x123456789ULL;
static struct sockaddr_storage RemoteAddr, LocalAddr;
static SOCKADDR_LEN AddrLen = sizeof(LocalAddr);
static unsigned short RtspPortNumber = 48010;
static const char *scenario;
static int request_size, reply_size, fragment, error_code;
static int opens, sleeps, interrupted_checks, seals, nodelays, sends, polls, reads, finishes, names, closes;
static int sent_bytes, read_bytes, parsed_bytes;
static uint32_t sent_hash = 2166136261u, parsed_hash = 2166136261u;

static bool is(const char *name) { return strcmp(scenario, name) == 0; }
static int LastSocketError(void) { return error_code; }
static void PltSleepMs(unsigned delay) { assert(delay == 500); sleeps++; }
static bool checkInterrupted(void) {
    interrupted_checks++;
    return (is("cancel") && sleeps == 1) || (is("cancel-late") && sleeps == 3);
}
#define ConnectionInterrupted (checkInterrupted())

static SOCKET connectTcpSocket(struct sockaddr_storage *address, int length, unsigned short port, int timeout) {
    assert(address == &RemoteAddr && length == AddrLen && port == RtspPortNumber && timeout == 10);
    opens++;
    if (is("connect-error")) {
        error_code = 10065;
    } else if (is("refused") || is("cancel") || is("cancel-late") || (is("retry") && opens <= 3)) {
        error_code = ECONNREFUSED;
    } else {
        return fixed_socket;
    }
    return INVALID_SOCKET;
}

static void closeSocket(SOCKET socket) { assert(socket == fixed_socket); closes++; }
static int enableNoDelay(SOCKET socket) { assert(socket == fixed_socket); nodelays++; return 0; }

static char *sealRtspMessage(PRTSP_MESSAGE request, int *size) {
    (void)request;
    seals++;
    if (is("seal-error")) return NULL;
    *size = request_size;
    char *data = malloc(request_size + 1u);
    assert(data != NULL);
    for (int i = 0; i < request_size; i++) data[i] = (char)(i * 13 + 17);
    return data;
}

static int send(SOCKET socket, const char *bytes, int count, int flags) {
    assert(socket == fixed_socket && count > 0 && count <= TCPv4_MSS && flags == 0);
    sends++;
    if ((is("send-error") && sends == 1) || (is("send-late-error") && sends == 2)) {
        error_code = 10053;
        return -1;
    }
    if (is("send-zero")) return 0;
    if (is("short-send") && count > 97) count = 97;
    for (int i = 0; i < count; i++) sent_hash = (sent_hash ^ (uint8_t)bytes[i]) * 16777619u;
    sent_bytes += count;
    return count;
}

static int pollSockets(struct pollfd *items, int count, int timeout) {
    assert(items[0].fd == fixed_socket && items[0].events == POLLIN && count == 1 && timeout == 15000);
    polls++;
    if (is("timeout") || (is("timeout-late") && polls == 2)) return 0;
    if (is("poll-error") || (is("poll-late-error") && polls == 2)) {
        error_code = 10038;
        return -1;
    }
    return 1;
}

static int recv(SOCKET socket, char *bytes, int count, int flags) {
    assert(socket == fixed_socket && count > 0 && count <= 16384 && flags == 0);
    assert(count == 16384 - read_bytes % 16384);
    reads++;
    if (is("read-error") || (is("read-late-error") && reads == 2)) {
        error_code = 10054;
        return -1;
    }
    if (count > fragment) count = fragment;
    if (count > reply_size - read_bytes) count = reply_size - read_bytes;
    for (int i = 0; i < count; i++) bytes[i] = (char)((i + read_bytes) * 19 + 7);
    read_bytes += count;
    return count;
}

static bool unsealRtspMessage(char *bytes, int count, PRTSP_MESSAGE response) {
    (void)response;
    finishes++;
    parsed_bytes = count;
    for (int i = 0; i < count; i++) parsed_hash = (parsed_hash ^ (uint8_t)bytes[i]) * 16777619u;
    return count > 0 && !is("parse-error");
}

static int getsockname(SOCKET socket, struct sockaddr *address, SOCKADDR_LEN *length) {
    assert(socket == fixed_socket && *length == AddrLen);
    names++;
    address->sa_family = 2;
    if (is("local-address-error")) {
        error_code = 10022;
        return -1;
    }
    return 0;
}

#ifdef PORTED
#include "client_rtsp_tcp.inc"
#else
static SOCKET sock = INVALID_SOCKET;
static void *extendBuffer(void *buffer, size_t size) { return realloc(buffer, size); }
#include "original.inc"
#endif

int main(int argc, char **argv) {
    if (argc != 5) return 2;
    scenario = argv[1];
    request_size = atoi(argv[2]);
    reply_size = atoi(argv[3]);
    fragment = atoi(argv[4]);
    if (is("local-address-present")) LocalAddr.ss_family = 23;
    int error;
    bool ok = transactRtspMessageTcp(NULL, NULL, &error);
    printf("%d %d %d %d %d %d %d %d %d %d %d %d %d %d %d %d %d %u %u\n",
           ok, error, opens, sleeps, interrupted_checks, seals, nodelays, sends, polls, reads, finishes,
           names, closes, LocalAddr.ss_family, sent_bytes, read_bytes, parsed_bytes, sent_hash, parsed_hash);
    return 0;
}
