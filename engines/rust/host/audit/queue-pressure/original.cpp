#include <chrono>
#include <iostream>
#include <string>
#include <thread>
#include "src/thread_safe.h"

using namespace std::chrono_literals;

int main(int argc, char **argv) {
  if (argc != 2) return 2;
  const std::string name = argv[1];
  if (name.rfind("capacity-", 0) == 0) {
    const auto cap = static_cast<std::uint32_t>(std::stoul(name.substr(9)));
    safe::queue_t<int> q {cap};
    for (int i = 1; i <= static_cast<int>(cap); ++i) q.raise(i);
    q.raise(99);
    std::cout << "peek=" << q.peek() << ";items=";
    bool first = true;
    while (q.peek()) {
      auto x = q.pop(1ms);
      if (!first) std::cout << ',';
      std::cout << *x;
      first = false;
    }
    std::cout << '\n';
  } else if (name == "timeout-empty") {
    safe::queue_t<int> q {3};
    auto x = q.pop(5ms);
    std::cout << "timeout=" << !x << ";peek=" << q.peek() << '\n';
  } else if (name == "timeout-data") {
    safe::queue_t<int> q {3};
    std::thread producer([&q] { std::this_thread::sleep_for(2ms); q.raise(41); });
    auto x = q.pop(500ms);
    producer.join();
    std::cout << "value=" << (x ? *x : -1) << ";peek=" << q.peek() << '\n';
  } else if (name == "stop-empty") {
    safe::queue_t<int> q {3};
    int outcome = 1;
    std::thread consumer([&] { auto x = q.pop(); outcome = x ? *x : 0; });
    std::this_thread::sleep_for(5ms);
    q.stop();
    consumer.join();
    q.raise(7);
    std::cout << "result=" << outcome << ";running=" << q.running() << ";peek=" << q.peek() << '\n';
  } else if (name == "stop-pending") {
    safe::queue_t<int> q {3};
    q.raise(7);
    q.stop();
    auto x = q.pop(1ms);
    std::cout << "result=" << (x ? *x : 0) << ";running=" << q.running() << ";peek=" << q.peek() << '\n';
  } else if (name == "normal") {
    safe::queue_t<int> q {4};
    q.raise(0); q.raise(1); q.raise(2);
    std::cout << "items=";
    for (int i = 0; i < 3; ++i) { if (i) std::cout << ','; std::cout << *q.pop(1ms); }
    std::cout << '\n';
  } else if (name == "close-empty") {
    safe::queue_t<int> q {4};
    q.stop();
    auto x = q.pop(1ms);
    std::cout << "closed=" << !x << '\n';
  } else if (name == "saturation-key") {
    safe::queue_t<int> q {3};
    q.raise(0); q.raise(1); q.raise(2); q.raise(3); q.raise(4); q.raise(5);
    std::cout << "items=";
    bool first = true;
    while (q.peek()) { auto x = q.pop(1ms); if (!first) std::cout << ','; std::cout << *x; first = false; }
    std::cout << '\n';
  } else if (name == "close-backlog") {
    safe::queue_t<int> q {4};
    q.raise(0); q.raise(1); q.stop();
    auto x = q.pop(1ms);
    std::cout << "received=" << bool(x) << ";peek=" << q.peek() << '\n';
  } else return 3;
}
