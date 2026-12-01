#include <boost/asio/io_context.hpp>
#include <boost/asio/ip/tcp.hpp>
#include <boost/asio/ip/v6_only.hpp>
#include <iostream>
#include <sstream>
#include <string>
#include <string_view>
#include <unordered_map>
#include <vector>

using namespace std::string_view_literals;

namespace config {
  struct {
    std::string address_family = "ipv4";
    std::string bind_address;
  } sunshine;
  #include "config.inc"
}

namespace net {
  namespace ip = boost::asio::ip;
  enum af_e { IPV4, BOTH };
  #include "network.inc"
}

struct endpoint {
  boost::asio::ip::address ip;
  boost::asio::ip::address address() const { return ip; }
};

struct metadata {
  std::string address;
  void put(std::string_view, std::string value) { address = std::move(value); }
};

using ENetSocket = SOCKET;
struct ENetAddress {
  sockaddr_storage address;
  int addressLength;
};

#include "udp_bind.inc"

bool bind_enet(net::af_e family, const std::string& host) {
  ENetAddress address{};
  if (enet_address_set_host(&address, host.c_str()) < 0) return false;
  const SOCKET socket = ::socket(family == net::IPV4 ? AF_INET : AF_INET6, SOCK_DGRAM, 0);
  if (socket == INVALID_SOCKET) return false;
  if (family == net::BOTH) {
    DWORD only_v6 = 0;
    if (setsockopt(socket, IPPROTO_IPV6, IPV6_V6ONLY, reinterpret_cast<const char*>(&only_v6), sizeof(only_v6)) != 0) {
      closesocket(socket);
      return false;
    }
  }
  const bool bound = enet_socket_bind(socket, &address) == 0;
  closesocket(socket);
  return bound;
}

void report(endpoint local_endpoint) {
  metadata tree;
  #include "local_ip.inc"
  const auto address = local_endpoint.address();
  std::cout << (net::normalize_address(address).is_v4() ? "v4" : "v6") << ' '
            << net::addr_to_normalized_string(address) << ' '
            << tree.address << ' ' << net::addr_to_url_escaped_string(address) << ":48010\n";
}

int main(int argc, char** argv) {
  if (argc == 4 && argv[1] == "bind"sv) {
    std::unordered_map<std::string, std::string> vars;
    if (argv[2] != "-"sv) vars["address_family"] = argv[2];
    if (argv[3] != "-"sv) vars["bind_address"] = argv[3];
    config::string_restricted_f(vars, "address_family", config::sunshine.address_family, {"ipv4", "both"});
    config::string_f(vars, "bind_address", config::sunshine.bind_address);
    const auto family = net::af_from_enum_string(config::sunshine.address_family);
    using boost::asio::ip::tcp;
    boost::asio::io_context io;
    boost::system::error_code error;
    tcp::acceptor acceptor(io);
    acceptor.open(family == net::IPV4 ? tcp::v4() : tcp::v6(), error);
    if (!error) {
      const auto address = boost::asio::ip::make_address(net::get_bind_address(family), error);
      if (!error) acceptor.bind(tcp::endpoint(address, 0), error);
    }
    const auto host = net::get_bind_address(family);
    const bool enet_bound = bind_enet(family, host);
    if (error || !enet_bound) std::cout << "invalid\n";
    else std::cout << host << '\n';
    return 0;
  }
  if (argc == 3 && argv[1] == "advertise"sv) {
    report({boost::asio::ip::make_address(argv[2])});
    return 0;
  }
  if (argc == 3 && argv[1] == "accepted"sv) {
    using boost::asio::ip::tcp;
    boost::asio::io_context io;
    tcp::acceptor acceptor(io);
    acceptor.open(tcp::v6());
    acceptor.set_option(boost::asio::ip::v6_only(false));
    acceptor.bind(tcp::endpoint(tcp::v6(), 0));
    acceptor.listen();
    tcp::socket client(io);
    client.connect({boost::asio::ip::make_address(argv[2]), acceptor.local_endpoint().port()});
    auto server = acceptor.accept();
    report({server.local_endpoint().address()});
    report({server.remote_endpoint().address()});
    return 0;
  }
  return 1;
}
