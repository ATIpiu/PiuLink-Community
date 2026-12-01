#include <winsock2.h>
#include <ws2tcpip.h>
#include <qos2.h>
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static const HANDLE fixture = (HANDLE)(uintptr_t)0x577;
static const QOS_FLOWID flow = 17;

static BOOL fail_at(const char *stage) {
    char selected[16] = {0};
    GetEnvironmentVariableA("PIULINK_QWAVE_FIXTURE", selected, sizeof(selected));
    if (strcmp(selected, stage) != 0)
        return FALSE;
    SetLastError(ERROR_NOT_SUPPORTED);
    return TRUE;
}

BOOL WINAPI FixtureCreate(PQOS_VERSION version, PHANDLE handle) {
    printf("create %u.%u\n", version->MajorVersion, version->MinorVersion);
    fflush(stdout);
    assert(!*handle);
    if (fail_at("create"))
        return FALSE;
    *handle = fixture;
    return TRUE;
}

BOOL WINAPI FixtureAdd(HANDLE handle, SOCKET socket,
    PSOCKADDR dest, QOS_TRAFFIC_TYPE type, DWORD flags, PQOS_FLOWID id) {
    assert(handle == fixture && socket != INVALID_SOCKET && *id == 0);
    char addr[INET6_ADDRSTRLEN] = {0};
    USHORT port;
    ULONG scope = 0;
    SOCKADDR_STORAGE peer;
    if (!dest) {
        int len = sizeof(peer);
        assert(getpeername(socket, (SOCKADDR *)&peer, &len) == 0);
        printf("qwave default peer\n");
        dest = (SOCKADDR *)&peer;
    }
    if (dest->sa_family == AF_INET) {
        SOCKADDR_IN *v4 = (SOCKADDR_IN *)dest;
        assert(InetNtopA(AF_INET, &v4->sin_addr, addr, sizeof(addr)));
        port = ntohs(v4->sin_port);
    } else {
        assert(dest->sa_family == AF_INET6);
        SOCKADDR_IN6 *v6 = (SOCKADDR_IN6 *)dest;
        assert(InetNtopA(AF_INET6, &v6->sin6_addr, addr, sizeof(addr)));
        port = ntohs(v6->sin6_port);
        scope = v6->sin6_scope_id;
    }
    printf("add %s port=%u scope=%lu type=%d flags=%lu\n", addr, port, scope, type, flags);
    fflush(stdout);
    if (fail_at("add"))
        return FALSE;
    *id = flow;
    return TRUE;
}

BOOL WINAPI FixtureRemove(HANDLE handle, SOCKET socket,
    QOS_FLOWID id, DWORD flags) {
    assert(handle == fixture && socket == 0 && id == flow && flags == 0);
    printf("remove %lu\n", id);
    fflush(stdout);
    return !fail_at("remove");
}

BOOL WINAPI FixtureClose(HANDLE handle) {
    assert(handle == fixture);
    // The original held its handle until process exit. The Rust driver checks
    // the additional per-socket close independently of the differential.
    fprintf(stderr, "closed\n");
    return !fail_at("close");
}
