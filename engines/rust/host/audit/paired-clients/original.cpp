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
void load(pt::ptree &tree) {
#include "load.inc"
    client_root = client;
}
#include "list.inc"
}
int main(int argc, char **argv) {
    if (argc != 2) return 2;
    pt::ptree tree;
    pt::read_json(argv[1], tree);
    nvhttp::load(tree);
#include "response.inc"
    std::cout << output_tree.dump() << '\n';
}
