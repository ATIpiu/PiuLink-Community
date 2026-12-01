#include <winsock2.h>
#include <windows.h>
#include <windns.h>
#include <codecvt>
#include <iostream>
#include <locale>
#include <memory>
#include <string>
#include <string_view>

using namespace std::literals;
const std::string SERVICE_TYPE_DOMAIN = "_nvstream._tcp.local";

std::string hostname;
unsigned short port;
std::string scenario;
DNS_SERVICE_INSTANCE registered_instance{};
DNS_SERVICE_INSTANCE removed_instance{};

namespace net {
  #include "instance_name.inc"
  unsigned short map_port(int) { return port; }
}
namespace nvhttp {
  constexpr int PORT_HTTP = 0;
}
namespace platf {
  std::string get_host_name() { return hostname; }
}
namespace utf_utils {
  std::wstring from_utf8(const std::string& text) {
    return std::wstring_convert<std::codecvt_utf8_utf16<wchar_t>>{}.from_bytes(text);
  }
}
namespace safe {
  template<class T> struct alarm {
    T result{};
    void ring(T value) { result = value; }
    void wait() {}
    T status() { return result; }
  };
  template<class T> using alarm_t = std::shared_ptr<alarm<T>>;
  template<class T> alarm_t<T> make_alarm() { return std::make_shared<alarm<T>>(); }
}

void print_status(std::string_view, DWORD) {}
void _DnsServiceFreeInstance(PDNS_SERVICE_INSTANCE) {}

std::string narrow(const wchar_t* input) {
  return std::wstring_convert<std::codecvt_utf8_utf16<wchar_t>>{}.to_bytes(input);
}

long _DnsServiceRegister(PDNS_SERVICE_REGISTER_REQUEST request, void*) {
  auto* instance = request->pServiceInstance;
  std::cout << "register " << narrow(instance->pszInstanceName) << ' ' << narrow(instance->pszHostName) << ' '
            << instance->wPort << ' ' << request->Version << ' ' << request->InterfaceIndex << ' '
            << request->unicastEnabled << ' ' << instance->dwPropertyCount << ' '
            << (instance->keys[0] == nullptr && instance->values[0] == nullptr)
            << ' ' << (instance->ip4Address == nullptr && instance->ip6Address == nullptr)
            << ' ' << instance->wPriority << ' ' << instance->wWeight << '\n';
  if (scenario == "start-error") return ERROR_ACCESS_DENIED;
  if (scenario == "callback-error" || scenario == "missing-instance") {
    request->pRegisterCompletionCallback(
      scenario == "callback-error" ? ERROR_ACCESS_DENIED : 0, request->pQueryContext, nullptr
    );
  } else {
    request->pRegisterCompletionCallback(0, request->pQueryContext, &registered_instance);
  }
  return DNS_REQUEST_PENDING;
}

long _DnsServiceDeRegister(PDNS_SERVICE_REGISTER_REQUEST request, void*) {
  std::cout << "remove " << (request->pServiceInstance == &registered_instance)
            << ' ' << request->InterfaceIndex << '\n';
  if (scenario == "remove-error") return ERROR_ACCESS_DENIED;
  request->pRegisterCompletionCallback(
    scenario == "remove-callback-error" ? ERROR_ACCESS_DENIED : 0,
    request->pQueryContext,
    scenario == "remove-callback-error" ? nullptr : &removed_instance
  );
  return DNS_REQUEST_PENDING;
}

#include "publisher.inc"

int main(int argc, char** argv) {
  if (argc != 4) return 2;
  auto encoded = std::string_view(argv[1]).substr(1);
  for (size_t i = 0; i < encoded.size(); i += 2) {
    hostname.push_back(static_cast<char>(std::stoi(std::string(encoded.substr(i, 2)), nullptr, 16)));
  }
  port = static_cast<unsigned short>(std::stoi(argv[2]));
  scenario = argv[3];
  PDNS_SERVICE_INSTANCE existing = nullptr;
  bool started = service(true, existing) == 0;
  std::cout << "registered " << started << '\n';
  if (started) {
    bool removed = service(false, existing) == 0;
    std::cout << "deregistered " << removed << '\n';
  }
}
