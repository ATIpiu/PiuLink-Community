#include <winsock2.h>
#include <ws2tcpip.h>
#include <qos2.h>
#include <array>
#include <cassert>
#include <iostream>
#include <memory>
#include <mutex>
#include <sstream>
#include <string_view>
#include <utility>

using namespace std::string_view_literals;

namespace boost::asio::ip {
    struct address_v4 {
        std::array<unsigned char, 4> bytes {};
        auto to_bytes() const { return bytes; }
    };
    struct address_v6 {
        std::array<unsigned char, 16> bytes {};
        ULONG scope {};
        auto to_bytes() const { return bytes; }
        auto scope_id() const { return scope; }
        bool is_v4_mapped() const {
            IN6_ADDR addr {};
            memcpy(&addr, bytes.data(), sizeof(addr));
            return IN6_IS_ADDR_V4MAPPED(&addr);
        }
    };
    struct address {
        address_v4 v4;
        address_v6 v6;
        bool ipv6;
        bool is_v6() const { return ipv6; }
        auto to_v4() const { return v4; }
        auto to_v6() const { return v6; }
    };
}

namespace util {
    template<typename F> struct fail_guard {
        F on_exit;
        ~fail_guard() { on_exit(); }
    };
}

enum class qos_data_type_e { audio, video };
struct deinit_t { virtual ~deinit_t() = default; };
static HANDLE qos_handle;
static decltype(QOSCreateHandle) *fn_QOSCreateHandle;
static decltype(QOSAddSocketToFlow) *fn_QOSAddSocketToFlow;
static decltype(QOSRemoveSocketFromFlow) *fn_QOSRemoveSocketFromFlow;
static std::ostringstream ignored;
#define BOOST_LOG(level) ignored
#define LoadLibraryExA(name, file, flags) LoadLibraryA(".\\fixture-qwave.dll")
#include "original.inc"
#undef LoadLibraryExA

int main(int argc, char **argv) {
    if (argc != 7)
        return 2;
    boost::asio::ip::address peer {};
    peer.ipv6 = std::string_view(argv[2]).find(':') != std::string_view::npos;
    if (peer.ipv6) {
        assert(InetPtonA(AF_INET6, argv[2], peer.v6.bytes.data()) == 1);
        peer.v6.scope = strtoul(argv[3], nullptr, 10);
    } else {
        assert(InetPtonA(AF_INET, argv[2], peer.v4.bytes.data()) == 1);
    }
    auto type = std::string_view(argv[1]) == "audio" ? qos_data_type_e::audio : qos_data_type_e::video;
    assert(SetEnvironmentVariableA("PIULINK_QWAVE_FIXTURE", argv[6]));
    const bool mapped = peer.ipv6 && peer.v6.is_v4_mapped();
    SOCKET sock = 123;
    if (mapped) {
        WSADATA data {};
        assert(WSAStartup(MAKEWORD(2, 2), &data) == 0);
        sock = socket(AF_INET6, SOCK_DGRAM, IPPROTO_UDP);
        assert(sock != INVALID_SOCKET);
        DWORD only = std::string_view(argv[6]) == "connect";
        assert(setsockopt(sock, IPPROTO_IPV6, IPV6_V6ONLY, (const char *)&only, sizeof(only)) == 0);
        SOCKADDR_IN6 local {};
        local.sin6_family = AF_INET6;
        assert(bind(sock, (const SOCKADDR *)&local, sizeof(local)) == 0);
    }
    auto active = enable_socket_qos(sock, peer, static_cast<uint16_t>(atoi(argv[4])), type, atoi(argv[5]) != 0);
    if (mapped) {
        SOCKADDR_STORAGE sender {};
        int size = sizeof(sender);
        assert(getpeername(sock, (SOCKADDR *)&sender, &size) == SOCKET_ERROR);
        assert(WSAGetLastError() == WSAENOTCONN);
        std::cout << "connectionless=1" << std::endl;
    }
    std::cout << "active=" << bool(active) << std::endl;
    active.reset();
    if (mapped) {
        closesocket(sock);
        WSACleanup();
    }
}
