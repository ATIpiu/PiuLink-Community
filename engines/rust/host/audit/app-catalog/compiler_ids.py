"""Check how an optimized Windows compiler formats Sunshine's CRC sign boundary."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


parser = argparse.ArgumentParser(description=__doc__)
for name in ("source", "cxx", "boost-include", "output"):
    parser.add_argument("--" + name, type=Path, required=True)
args = parser.parse_args()
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="id-compiler-", dir=args.output)).resolve()
compiler = args.cxx.resolve()
env = dict(os.environ, PATH=str(compiler.parent) + os.pathsep + os.environ["PATH"])
revision = "14ffa6fdaa53f7b51512be2b3d24f3939695403c"
source = subprocess.check_output(["git", "-C", str(args.source), "show", revision + ":src/process.cpp"], encoding="utf-8")
start = source.index("  uint32_t calculate_crc32(")
end = source.index("  std::optional<proc::proc_t> parse(", start)
body = """
#include <algorithm>
#include <boost/crc.hpp>
#include <cstdlib>
#include <cstdint>
#include <iostream>
#include <optional>
#include <sstream>
#include <string>
#include <tuple>
#include <vector>
#define DEFAULT_APP_IMAGE_PATH "assets/box.png"
std::string validate_app_image_path(const std::string &path) {
    return path.empty() ? DEFAULT_APP_IMAGE_PATH : path;
}
std::optional<std::string> calculate_sha256(const std::string &) { std::abort(); }
""" + source[start:end] + """
int main(int argc, char **argv) {
    if (argc != 2) return 2;
    auto [base, indexed] = calculate_app_id(argv[1], "", 0);
    std::cout << calculate_crc32(argv[1]) << ' ' << base << ' ' << indexed;
}
"""
(work / "check.cpp").write_text(body, encoding="utf-8")
if compiler.name.lower() == "cl.exe":
    options = ["/nologo", "/std:c++20", "/EHsc", "/O2", "/I" + str(args.boost_include.resolve()), "check.cpp", "/Fe:check.exe"]
else:
    options = ["-std=c++20", "-O2", "-I", str(args.boost_include.resolve()), "check.cpp", "-o", "check.exe"]
subprocess.run([compiler, *options], cwd=work, env=env, check=True)
rows = {}
for title, expected in (("App-94-^@.g", 0), ("App-10-1[dV", 2147483648), ("Desktop", None)):
    crc, base, indexed = subprocess.check_output([work / "check.exe", title], cwd=work, env=env, text=True).split()
    if expected is not None:
        assert int(crc) == expected and abs(int(base)) == expected
    rows[title] = {"crc32": int(crc), "base_text": base, "indexed_text": indexed}
receipt = {"compiler": str(compiler), "options": options, "source": revision, "applications": rows}
(work / "receipt.json").write_text(json.dumps(receipt, indent=2), encoding="utf-8")
print(work / "receipt.json")
