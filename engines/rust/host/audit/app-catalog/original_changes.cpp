#include <algorithm>
#include <fstream>
#include <iostream>
#include <nlohmann/json.hpp>

int main(int argc, char** argv) {
    if (argc != 2) return 2;
    using nlohmann::json;
    auto input = json::parse(std::ifstream(argv[1]));
    try {
        auto file_tree = json::parse(input.at("catalog").get<std::string>());
        if (input.contains("save")) {
            auto input_tree = input.at("save");
#include "save.inc"
        } else {
            const int index = input.at("delete").get<int>();
            auto& apps = file_tree["apps"];
            if (index < 0 || index >= static_cast<int>(apps.size())) {
                throw std::out_of_range("invalid index");
            }
            auto new_apps = json::array();
#include "delete.inc"
        }
        std::cout << json{{"catalog", file_tree}, {"status", true}}.dump() << '\n';
    } catch (const std::exception&) {
        std::cout << "{\"status\":false}\n";
    }
}
