#include "display_device/retry_scheduler.h"

#include <chrono>
#include <iostream>
#include <set>
#include <string>
#include <string_view>
#include <tuple>

using namespace display_device;
using namespace std::chrono_literals;
using Clock = std::chrono::steady_clock;

struct Trace {
    std::mutex mutex;
    std::condition_variable changed;
    std::vector<std::pair<std::string, Clock::time_point>> events;
    const std::thread::id caller = std::this_thread::get_id();
    bool initial_on_caller = false;

    void add(std::string event) {
        std::lock_guard lock(mutex);
        if (events.empty()) initial_on_caller = std::this_thread::get_id() == caller;
        events.emplace_back(std::move(event), Clock::now());
        changed.notify_one();
    }

    void wait_for(size_t count) {
        std::unique_lock lock(mutex);
        if (!changed.wait_for(lock, 17s, [&] { return events.size() >= count; })) {
            throw std::runtime_error("timed out waiting for callback");
        }
    }
};

struct SingleDisplayConfiguration {
    char generation;
};

const std::vector<std::pair<std::string_view, int>> outcomes{
    {"ok", 0}, {"wait", 1}, {"device", 2}, {"primary", 3}, {"mode", 4}, {"hdr", 5}, {"persist", 6},
};

struct SettingsManagerInterface {
    #include "pinned-result-enums.inc"

    struct Device {
        std::string m_device_id, m_friendly_name;
    };

    Trace& trace;
    std::vector<std::string_view> first, replacement;
    size_t first_index = 0, replacement_index = 0;

    ApplyResult applySettings(const SingleDisplayConfiguration& config) {
        const bool is_first = config.generation == 'A';
        const auto& results = is_first ? first : replacement;
        auto& index = is_first ? first_index : replacement_index;
        if (index >= results.size()) std::terminate();
        const auto result = results[index++];
        trace.add(std::string(1, config.generation) + ":" + std::string(result));
        if (result == "exception") throw std::runtime_error("injected apply exception");
        for (const auto& [name, raw] : outcomes) {
            if (result == name) return static_cast<ApplyResult>(raw);
        }
        std::terminate();
    }

    std::vector<Device> enumAvailableDevices() { return {{"display", "Test screen"}}; }

    RevertResult revertSettings() {
        trace.add("restore");
        return RevertResult::Ok;
    }
};

// The injected revert always succeeds, so the diagnostic logging branches are unreachable.
#define BOOST_LOG(level) std::clog
template<class T> const char* toJson(const T&) { return ""; }

struct Reference {
    struct Data {
        std::mutex mutex;
        std::unique_ptr<RetryScheduler<SettingsManagerInterface>> sm_instance;
        std::chrono::milliseconds config_revert_delay{};
    } DD_DATA;

    #include "pinned-display-callbacks.inc"
};

std::vector<std::string_view> split(std::string_view values) {
    std::vector<std::string_view> result;
    while (!values.empty()) {
        const auto comma = values.find(',');
        result.push_back(values.substr(0, comma));
        if (comma == std::string_view::npos) break;
        values.remove_prefix(comma + 1);
    }
    return result;
}

int main(int argc, char** argv) {
    if (argc != 5 && argc != 6) return 2;
    const std::string_view action(argv[3]);
    const auto count = std::stoul(argv[4]);
    const bool timing = argc == 6 && std::string_view(argv[5]) == "timing";
    Logger::get().setLogLevel(Logger::LogLevel::fatal);

    Trace trace;
    Reference reference;
    using Scheduler = RetryScheduler<SettingsManagerInterface>;
    reference.DD_DATA.sm_instance = std::make_unique<Scheduler>(
        std::make_unique<SettingsManagerInterface>(SettingsManagerInterface{
            .trace = trace, .first = split(argv[1]), .replacement = split(argv[2])
        })
    );
    auto& scheduler = *reference.DD_DATA.sm_instance;

    reference.configure_display(SingleDisplayConfiguration{'A'});
    if (!trace.initial_on_caller) return 3;
    if (action != "none") {
        std::this_thread::sleep_for(250ms);
        if (action == "disconnect" || action == "disconnect-delayed") {
            trace.add("disconnect");
            if (action == "disconnect-delayed") reference.DD_DATA.config_revert_delay = 400ms;
            reference.revert_configuration();
        } else if (action == "replace") {
            trace.add("replace");
            reference.configure_display(SingleDisplayConfiguration{'B'});
        } else if (action == "retained" || action == "share" || action == "bind") {
            // The pinned lifecycle does not reschedule display configuration for these events.
            trace.add(std::string(action));
        } else if (action == "shutdown") {
            trace.add("shutdown");
            reference.revert_configuration_unlocked(Reference::revert_option_e::try_once);
        } else {
            return 2;
        }
    }

    trace.wait_for(count);
    // The public isScheduled() accessor itself does not lock. Take the scheduler's lock
    // so this also waits for the callback and its stop token to finish.
    const bool scheduled = scheduler.execute([&](auto&) { return scheduler.isScheduled(); });
    reference.DD_DATA.sm_instance.reset();

    const auto start = trace.events[0].second;
    for (const auto& [event, time] : trace.events) {
        std::cout << event;
        if (timing) std::cout << '@' << std::chrono::duration_cast<std::chrono::milliseconds>(time - start).count();
        std::cout << '\n';
    }
    std::cout << (scheduled ? "waiting" : "idle") << '\n';
}
