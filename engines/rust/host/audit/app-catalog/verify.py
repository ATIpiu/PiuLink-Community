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
revision = "14ffa6fdaa53f7b51512be2b3d24f3939695403c"
def pinned(filename):
    return subprocess.check_output(["git", "-C", str(args.source), "show", f"{revision}:src/{filename}"], encoding="utf8")

src = pinned("process.cpp")
web = pinned("confighttp.cpp")
config = pinned("config.cpp")
(work / "config.inc").write_text(between(config, "  bool endline(char ch)", "  template<typename T, typename F>") +
                                 between(config, "  bool to_bool(", "  void double_f(") +
                                 between(config, "  void list_prep_cmd_f(", "  void list_int_f("))
(work / "prep.inc").write_text(between(src, "std::vector<proc::cmd_t> prep_cmds;", "std::vector<std::string> detached;"))
(work / "functions.inc").write_text(between(src, "std::string_view::iterator find_match(", "std::optional<proc::proc_t> parse("))
(work / "ids.inc").write_text(between(src, "auto possible_ids = calculate_app_id(", "ctx.name ="))
(work / "management.inc").write_text(between(web, "const std::vector<std::string> boolean_keys", "send_response(response, file_tree);"))
run(args.cxx.resolve(), "-std=c++20", "-O1", "-I", args.json_include.resolve(), "-iquote", work,
    audit / "original.cpp", "-lcrypto", "-o", "original.exe")
compiler_bounds = {title: json.loads(run(work / "original.exe", "--id-text", title, capture_output=True).stdout)
                   for title in ("App-94-^@.g", "App-10-1[dV", "Desktop")}
(work / "original-id-text.json").write_text(json.dumps(compiler_bounds, indent=2), encoding="utf8")
manifest = (host / "Cargo.toml").read_text().split("[[example]]", 1)[0]
manifest = manifest.replace('default-run = "piulink-stream-host"', 'default-run = "catalog-audit"')
manifest = manifest.replace('path = ".."', 'path = ' + json.dumps(host.parent.as_posix()))
(work / "Cargo.toml").write_text(manifest + '\n[workspace]\n[[bin]]\nname="catalog-audit"\npath="src/main.rs"\n')
shutil.copy(host / "Cargo.lock", work)
(work / "src").mkdir()
shutil.copy(audit / "candidate.rs", work / "src/main.rs")
shutil.copy(host / "src/app_catalog.rs", work / "src")
shutil.copytree(host / "src/app_catalog", work / "src/app_catalog")
for module in ("engine_config", "display_remap", "display_hdr_policy", "display_preparation", "display_release"):
    shutil.copy(host / f"src/{module}.rs", work / "src")
shutil.copy(host.parent / "integration/wire/app_id.rs", work / "src")
shutil.copytree(host / "assets", work / "assets")
build = run(args.cargo.resolve(), "build", "--locked", "--offline", "--bin", "catalog-audit", "--message-format=json",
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
for name, path in (("direct-default", "assets/box.png"), ("dotted", "./assets/box.png"),
                   ("backslash", r"assets\box.png"), ("nested-override", "assets/box.png")):
    cases["image-" + name] = {"env": {}, "apps": [{"name":"Custom", "image-path":path}, {"name":"Custom"}]}
cases["empty-environment-array"] = {"env": [], "apps": [{"name":"Desktop"}]}
for i, title in enumerate(("$(())", "$(Q(A(B)C))", "$(Q(A(B)C))x", "$(Q(A(B)C)", "$(((", "$$(", "x)$(Q(A(B)C))")):
    cases[f"matching-brackets-{i}"] = {"env": {"Q(A(B)C)": "matched", "()": "empty"}, "apps": [{"name":title}]}
for i, value in enumerate(("  +0012tail", "-2147483648", "2147483648", "bad", False, 5)):
    cases["options-" + str(i)] = {"env": {}, "apps": [{"name":"A", "elevated":"TRUE", "auto-detach":"true",
        "wait-all":"1", "exclude-global-prep-cmd":"false", "exit-timeout":value}]}
rows = []
configs = {}
global_steps = [{"do":"first $(QA_SETTING)","undo":"undo-first"}, {"undo":"undo-only"}]
for name, options, conf in [
    ("global", {}, "global_prep_cmd = " + json.dumps(global_steps)),
    ("multiline", {}, "unrelated = [\n1,2\n]\r\nglobal_prep_cmd = " + json.dumps(global_steps,indent=2)),
    ("comments", {}, "# global_prep_cmd=[]\nglobal_prep_cmd = [\n# comment\n" + json.dumps(global_steps[0]) + "\n]"),
    ("duplicate", {}, "global_prep_cmd=[]\nglobal_prep_cmd=" + json.dumps(global_steps)),
    ("undo-only", {}, 'global_prep_cmd=[{"undo":"undo-global"}]'),
    ("without-local", {"prep-cmd":[]}, "global_prep_cmd=" + json.dumps(global_steps)),
    ("empty", {}, "global_prep_cmd = []"),
    ("malformed", {}, 'global_prep_cmd=[{"do":"unterminated"}'),
] + [("exclude-"+str(i), {"exclude-global-prep-cmd":v}, "global_prep_cmd="+json.dumps(global_steps))
     for i,v in enumerate((True,False,"true","false",1,0,"1","0","unknown"))]:
    name = "prep-" + name
    cases[name] = {"env":{"QA_SETTING":"expanded"}, "apps":[
        {"name":"First", "prep-cmd":[{"do":"local","undo":"undo-local"}], **options},
        {"name":"Second", "exclude-global-prep-cmd":True}]}
    configs[name] = conf
for i, value in enumerate(("true", "yes", "enable", "enabled", "on", "1", "01", "11", "setting1",
                           "false", "no", "disable", "off", "0", "TRUE", "ON", "True", "garbage",
                           "", "false  # silence", "true\nstream_audio=false", "false\nstream_audio=true")):
    name = f"stream-audio-{i}"
    cases[name] = cases["defaults"]
    configs[name] = "stream_audio=" + value
for name, document in cases.items():
    directory = work / name
    directory.mkdir()
    if name in configs:
        (directory / "sunshine.conf").write_bytes(configs[name].encode())
    shutil.copytree(host / "assets", directory / "assets")
    if name == "image-nested-override":
        (directory / "assets/assets").mkdir()
        shutil.copy(host / "assets/steam.png", directory / "assets/assets/box.png")
    (directory / "custom.PNG").write_bytes((host / "assets/desktop.png").read_bytes())
    (directory / "bad.png").write_bytes(b"not a PNG")
    path = directory / "apps.json"
    path.write_text(json.dumps(document, ensure_ascii=False), encoding="utf8")
    rows.append({"name": name, "args": [str(path)]})
for label, payload in (("empty", ""), ("check", b"123456789".hex()), ("unicode", "桌面🎮".encode().hex()),
                       ("binary", bytes(range(256)).hex()), ("zero", "9d0ad96d"), ("one", "dc0ca8b6"),
                       ("signed-max", "2c70caa4"), ("signed-min", "4e85ec36"),
                       ("signed-min-next", "0f839ded"), ("all-ones", "ffffffff")):
    for index in (0, 10, 2147483647):
        # C++ abs(INT_MIN) has no portable representation. Record the checksum
        # here and check the deployed compiler spellings with compiler_ids.py.
        command = "--crc-only" if label == "signed-min" else "--crc"
        rows.append({"name": f"crc-{label}-{index}", "args": [command, payload, str(index)]})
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
