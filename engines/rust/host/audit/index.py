"""Index an already patched Sunshine checkout. Requires tree-sitter, tree-sitter-c and tree-sitter-cpp."""
import argparse
import csv
import hashlib
from pathlib import Path
import re
import subprocess

import tree_sitter_c
import tree_sitter_cpp
from tree_sitter import Language, Parser

# LF-normalized source used to record the four functions in audit/colorspace.
COLOR_SOURCE = "b402e09fce82fbc367dfa60d3c5ed27656f5a0f22ec87334285dd907cf2bf47e"


def rows(path, header, data):
    with path.open("w", newline="", encoding="utf-8") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow(header)
        writer.writerows(data)


def tracked(root):
    listing = subprocess.check_output(["git", "-C", str(root), "ls-files", "-co", "--exclude-standard", "-z"])
    return sorted(set(listing.decode("utf-8").strip("\0").split("\0")))


def functions(parser, code):
    tree = parser.parse(code)
    stack = [tree.root_node]
    while stack:
        node = stack.pop()
        if node.type == "function_definition":
            decl = node.child_by_field_name("declarator")
            name = decl
            while name is not None and name.child_by_field_name("declarator") is not None:
                name = name.child_by_field_name("declarator")
            yield (node.start_point.row + 1, node.end_point.row + 1,
                   " ".join(name.text.decode("utf-8", errors="replace").split()) if name is not None else "?")
        stack.extend(reversed(node.named_children))


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("checkout", type=Path)
    cli.add_argument("output", type=Path)
    options = cli.parse_args()
    root = options.checkout
    output = options.output
    output.mkdir(parents=True, exist_ok=True)
    parsers = [Parser(Language(tree_sitter_cpp.language())), Parser(Language(tree_sitter_c.language()))]
    files, symbols = [], []
    for key in tracked(root):
        path = root / key
        scope = "repository support or assets"
        line_count = ""
        if not path.is_file():
            scope = "pinned dependency or absent checkout entry"
        elif key.startswith(("src/platform/linux/", "src/platform/macos/")):
            scope = "other operating system"
        elif key.startswith(("src/", "tools/", "src_assets/windows/")) and path.suffix in {".c",".cpp",".h",".hpp",".inl",".hlsl",".hlsli"}:
            code = path.read_bytes()
            line_count = len(code.splitlines())
            scope = "Windows shader" if path.suffix in {".hlsl",".hlsli"} else "Windows or shared native code"
            if scope != "Windows shader":
                color_contract = (key == "src/video_colorspace.cpp" and
                                  hashlib.sha256(code.replace(b"\r\n", b"\n")).hexdigest() == COLOR_SOURCE)
                for begin, end, name in functions(parsers[path.suffix == ".c"], code):
                    status = "color contract replayed (audit/colorspace)" if color_contract else "unreviewed"
                    symbols.append((key, begin, end, name, status))
        files.append((key, scope, line_count))
    rows(output/"source-files.csv", ["path","scope","physical_lines_in_native_scope"], files)
    rows(output/"native-functions.csv", ["path","start_line","end_line","definition","equivalence"], symbols)
    # Count routes by (verb, path), including multiple operations on the same path.
    original = (root/"src/confighttp.cpp").read_text(encoding="utf-8")
    routes = re.findall(r'server\.resource\["\^(/api/[^"]*?)\$"\]\["([A-Z]+)"\]', original)
    # Manually reviewed against host/src/admin.rs. Presence is not equivalence.
    present = {("GET",p) for p in ["/api/apps","/api/config","/api/clients/list","/api/piulink/state"]}
    present.update({("POST","/api/piulink/prepared"),("POST","/api/piulink/device-access")})
    validated = {("GET", "/api/clients/list"): "paired-clients replay and Windows profile test",
                 ("GET", "/api/apps"): "app-catalog replay and Windows profile test",
                 ("POST", "/api/apps/close"): "Windows native management close; browser token parity open"}
    rows(output/"management-routes.csv", ["verb","original_path","rust_handler"],
         [(verb,path,validated.get((verb,path), "present; equivalence open" if (verb,path) in present else "absent")) for path,verb in routes])
    print(f"{len(files)} source entries; {len(symbols)} parsed native definitions; {len(routes)} management operations")


if __name__ == "__main__":
    main()
