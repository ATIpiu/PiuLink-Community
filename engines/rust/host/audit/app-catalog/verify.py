"""Record Windows catalog parsing and image-based IDs against the original sources."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

p = argparse.ArgumentParser()
for arg in ("source", "json-include", "cxx", "cargo", "rust-anything", "output"):
    p.add_argument("--" + arg, type=Path, required=True)
args = p.parse_args()
audit = Path(__file__).resolve().parent
host = audit.parents[1]
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="app-catalog-", dir=args.output)).resolve()
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])
def run(*cmd, **kwargs):
    return subprocess.run(cmd, cwd=work, env=env, check=True, **kwargs)
def between(text, start, end):
    a = text.index(start)
    return text[a:text.index(end, a)]
src = (args.source / "src/process.cpp").read_text(encoding="utf8")
web = (args.source / "src/confighttp.cpp").read_text(encoding="utf8")
(work / "functions.inc").write_text(between(src, "std::string_view::iterator find_match(", "std::optional<proc::proc_t> parse("))
(work / "ids.inc").write_text(between(src, "auto possible_ids = calculate_app_id(", "ctx.name ="))
(work / "management.inc").write_text(between(web, "const std::vector<std::string> boolean_keys", "send_response(response, file_tree);"))
run(args.cxx.resolve(), "-std=c++20", "-O1", "-I", args.json_include.resolve(), "-iquote", work,
    audit / "original.cpp", "-lcrypto", "-o", "original.exe")
manifest = (host / "Cargo.toml").read_text().replace('default-run = "piulink-stream-host"', 'default-run = "catalog-audit"')
(work / "Cargo.toml").write_text(manifest + '\n[workspace]\n[[bin]]\nname="catalog-audit"\npath="src/main.rs"\n')
shutil.copy(host / "Cargo.lock", work)
(work / "src").mkdir()
shutil.copy(audit / "candidate.rs", work / "src/main.rs")
shutil.copy(host / "src/app_catalog.rs", work / "src")
shutil.copy(host.parent / "integration/wire/app_id.rs", work / "src")
shutil.copytree(host / "assets", work / "assets")
build = run(args.cargo.resolve(), "build", "--locked", "--bin", "catalog-audit", "--message-format=json",
            stdout=subprocess.PIPE, text=True)
exe = next(a["executable"] for a in map(json.loads, build.stdout.splitlines())
           if a.get("target", {}).get("name") == "catalog-audit" and a.get("executable"))
shutil.copy(exe, work / "candidate.exe")
cases = {"defaults": json.loads((host / "assets/apps.json").read_bytes()), "none": {"apps": [], "env": {}},
         "duplicates": {"apps": [{"name": "相同"}] * 3, "env": {}},
         "environment": {"env": {"Z": "Hello", "A": "$(z) world", "x(y)": "ok"},
                         "apps": [{"name": "$(a) $$(z) $(X(y)) $(unknown) $end$"}]},
         "bad-name": {"apps": [{}], "env": {}}, "no-apps": {"env": {}},
         "rich": {"env": {}, "apps": [{"name": "<&> 🎮", "cmd": "example", "wait-all": True,
                    "custom": [1,2], "detached": ["example"], "prep-cmd": [{"elevated": "true"}, {"elevated": "false"}]}]}}
for img in ("box.png", "missing.png", "bad.png", "desktop-alt.png", "./assets/steam.png", "custom.PNG", "custom.jpg"):
    cases["image-" + Path(img).name] = {"env": {}, "apps": [{"name":"Custom", "image-path":img}]}
for i, value in enumerate(("  +0012tail", "-2147483648", "2147483648", "bad", False, 5)):
    cases["options-" + str(i)] = {"env": {}, "apps": [{"name":"A", "elevated":"TRUE", "auto-detach":"true",
        "wait-all":"1", "exclude-global-prep-cmd":"false", "exit-timeout":value}]}
rows = []
for name, document in cases.items():
    directory = work / name
    directory.mkdir()
    shutil.copytree(host / "assets", directory / "assets")
    (directory / "custom.PNG").write_bytes((host / "assets/desktop.png").read_bytes())
    (directory / "bad.png").write_bytes(b"not a PNG")
    path = directory / "apps.json"
    path.write_text(json.dumps(document, ensure_ascii=False), encoding="utf8")
    rows.append({"name": name, "args": [str(path)]})
for exe in ("original.exe", "candidate.exe"):
    primary = json.loads(run(work / exe, *rows[0]["args"], capture_output=True).stdout)
    assert [r["name"] for r in primary["apps"]] == ["Desktop", "Steam Big Picture"]
    assert primary["apps"][0]["png"] == hashlib.sha256((host / "assets/desktop.png").read_bytes()).hexdigest()
(work / "inputs.jsonl").write_text("".join(json.dumps(r) + "\n" for r in rows))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "app-catalog", "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w") as report:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=report)
result = json.loads((work / "replay.json").read_text())
if (result["passed"], result["total"], result["skipped"]) != (len(rows), len(rows), 0):
    raise RuntimeError("incomplete catalog replay: " + str(work))
print(work / "replay.json")
