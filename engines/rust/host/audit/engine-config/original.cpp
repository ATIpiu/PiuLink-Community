#include <algorithm>
#include <fstream>
#include <iostream>
#include <sstream>
#include <string_view>
#include <unordered_map>
#include <nlohmann/json.hpp>

#define BOOST_LOG(level) if (false) std::cerr
#define KITTY_WHILE_LOOP(x,y,z) {x; while(y) z}
#define TUPLE_2D(a,b,expr) auto [a,b] = expr
#include "original_parser.inc"

int main(int argc, char** argv) {
    if (argc != 2) return 2;
    auto fixture = nlohmann::json::parse(std::ifstream(argv[1]));
    if (fixture.contains("config")) {
        std::cout << nlohmann::json(parse_config(fixture.at("config").get<std::string>())).dump() << '\n';
    } else {
        auto input_tree = fixture.at("document");
        std::stringstream config_stream;
#include "original_save.inc"
        std::cout << nlohmann::json(config_stream.str()).dump() << '\n';
    }
}
