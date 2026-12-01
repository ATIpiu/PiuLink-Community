#include <boost/algorithm/string.hpp>
#include <boost/crc.hpp>
#include <boost/process/v1/environment.hpp>
#include <boost/property_tree/json_parser.hpp>
#include <nlohmann/json.hpp>
#include <openssl/evp.h>
#include <openssl/sha.h>
#include <filesystem>
#include <fstream>
#include <iomanip>
#include <iostream>
#include <memory>
#include <optional>
#include <set>
#include <sstream>
using namespace std::literals;
namespace fs = std::filesystem;
namespace pt = boost::property_tree;
using nlohmann::json;
#define SUNSHINE_ASSETS_DIR "assets"
#define DEFAULT_APP_IMAGE_PATH SUNSHINE_ASSETS_DIR "/box.png"
#define BOOST_LOG(level) if (false) std::cerr
namespace crypto {
struct Free { void operator()(EVP_MD_CTX *p) const { EVP_MD_CTX_free(p); } };
using md_ctx_t = std::unique_ptr<EVP_MD_CTX, Free>;
}
#include "functions.inc"
namespace proc {
struct cmd_t { std::string do_cmd, undo_cmd; bool elevated; };
}
namespace config {
using prep_cmd_t = proc::cmd_t;
struct { std::vector<prep_cmd_t> prep_cmds; } sunshine;
#define KITTY_WHILE_LOOP(x,y,z) {x; while(y) z}
#define TUPLE_2D(a,b,expr) auto [a,b] = expr
#include "config.inc"
}

int main(int argc, char **argv) {
    if (argc == 3 && std::string_view(argv[1]) == "--id-text") {
        const auto [base, indexed] = calculate_app_id(argv[2], "", 0);
        std::cout << json({{"crc", calculate_crc32(argv[2])}, {"base_text", base}, {"indexed_text", indexed}}).dump() << '\n';
        return 0;
    }
    if (argc == 4 && (std::string_view(argv[1]) == "--crc" || std::string_view(argv[1]) == "--crc-only")) {
        std::string data, hex = argv[2];
        for (size_t i = 0; i < hex.size(); i += 2)
            data.push_back(static_cast<char>(std::stoi(hex.substr(i, 2), nullptr, 16)));
        if (std::string_view(argv[1]) == "--crc-only") {
            std::cout << calculate_crc32(data) << '\n';
            return 0;
        }
        const auto [base, indexed] = calculate_app_id(data, "", std::stoi(argv[3]));
        std::cout << json({{"crc", calculate_crc32(data)}, {"ids", {std::stoi(base), std::stoi(indexed)}}}).dump() << '\n';
        return 0;
    }
    if (argc != 2) return 2;
    fs::current_path(fs::path(argv[1]).parent_path());
    bool stream_audio = true;
    try {
        std::ifstream file("sunshine.conf", std::ios::binary);
        std::ostringstream buffer;
        buffer << file.rdbuf();
        auto vars = config::parse_config(buffer.str());
        config::bool_f(vars,"stream_audio",stream_audio);
        config::list_prep_cmd_f(vars,"global_prep_cmd",config::sunshine.prep_cmds);
    } catch (const std::exception &) {
        std::cout << "\"invalid-config\"\n";
        return 0;
    }
    json result;
    result["stream_audio"] = stream_audio;
    try {
        auto file_tree = json::parse(std::ifstream(argv[1]));
#include "management.inc"
        result["management"] = file_tree;
    } catch (const std::exception &) { result["management"] = "invalid"; }
    result["apps"] = json::array();
    try {
        pt::ptree tree;
        pt::read_json(argv[1], tree);
        auto &apps_node = tree.get_child("apps");
        auto &env_vars = tree.get_child("env");
        auto this_env = boost::this_process::environment();
        for (auto &[name, val] : env_vars) this_env[name] = parse_env_val(this_env, val.get_value<std::string>());
        std::set<std::string> ids;
        int i = 0;
        for (auto &[_, app_node] : apps_node) {
            auto name = parse_env_val(this_env, app_node.get<std::string>("name"));
            struct { std::string image_path, id; } ctx;
            ctx.image_path = parse_env_val(this_env, app_node.get<std::string>("image-path", ""));
#include "ids.inc"
            auto image = validate_app_image_path(ctx.image_path);
            auto prep_nodes_opt = app_node.get_child_optional("prep-cmd"s);
            auto exclude_global_prep = app_node.get_optional<bool>("exclude-global-prep-cmd"s);
#include "prep.inc"
            auto steps = json::array();
            for (const auto &step : prep_cmds) steps.push_back({step.do_cmd,step.undo_cmd});
            result["apps"].push_back({{"name",name},{"id",std::stoi(ctx.id)},{"png",calculate_sha256(image).value()},{"prep",steps}});
        }
    } catch (const std::exception &) { result["apps"] = json::array(); }
    std::cout << result.dump() << '\n';
}
