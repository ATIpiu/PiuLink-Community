#include <boost/property_tree/json_parser.hpp>
#include <nlohmann/json.hpp>
#include <fstream>
#include <iostream>
#include <mutex>
#include <string>
#include <vector>
using namespace std::string_literals;
namespace pt = boost::property_tree;

// Only the random UUID generator is replaced: pairings have no reproducible UUID on import.
namespace uuid_util {
struct uuid_t {
    static uuid_t generate() { return {}; }
    std::string string() const {
        static unsigned int sequence = 0;
        return "imported-" + std::to_string(sequence++);
    }
};
}
namespace nvhttp {
#include "types.inc"
std::mutex client_state_mutex;
client_t client_root;
std::vector<int> cert_chain;
void save_state() {}
void load_state() {}
void load(pt::ptree &tree) {
#include "load.inc"
    client_root = client;
}
#include "list.inc"
#include "changes.inc"
}
int main(int argc, char **argv) {
    if (argc != 2) return 2;
    pt::ptree tree;
    pt::read_json(argv[1], tree);
    nvhttp::load(tree);
    auto fixture = nlohmann::json::parse(std::ifstream(argv[1]));
    if (fixture.contains("changes")) {
        auto trace = nlohmann::json::array();
        for (const auto& change : fixture.at("changes")) {
            bool found = true;
            if (change.at(0) == "clear") nvhttp::erase_all_clients();
            else if (change.at(0) == "remove") found = nvhttp::unpair_client(change.at(1).get<std::string>());
            else found = nvhttp::set_client_enabled(change.at(1).get<std::string>(), change.at(2).get<bool>());
            trace.push_back({{"found", found}, {"named_certs", nvhttp::get_all_clients()}});
        }
        std::cout << trace.dump() << '\n';
        return 0;
    }
#include "response.inc"
    std::cout << output_tree.dump() << '\n';
}
