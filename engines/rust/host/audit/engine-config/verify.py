"""Replay the original Sunshine configuration parser and serializer."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


parser = argparse.ArgumentParser(description=__doc__)
for name in ("source", "json-include", "cxx", "cargo", "rust-anything", "output"):
    parser.add_argument("--" + name, type=Path, required=True)
args = parser.parse_args()
audit = Path(__file__).resolve().parent
host = audit.parents[1]
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="engine-config-", dir=args.output)).resolve()
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])


def run(*cmd, **kwargs):
    return subprocess.run(cmd, cwd=work, env=env, check=True, **kwargs)


def extract(file, start, end):
    code = (args.source / "src" / file).read_text(encoding="utf-8")
    begin = code.index(start)
    return code[begin:code.index(end, begin)]


(work / "original_parser.inc").write_text(extract("config.cpp", "  bool endline(char ch)", "  void string_f("))
(work / "original_save.inc").write_text(extract("confighttp.cpp",
    "      for (const auto &[k, v] : input_tree.items()) {", "      file_handler::write_file(config::sunshine.config_file"))
run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", args.json_include.resolve(), "-iquote", work,
    audit / "original.cpp", "-o", "original.exe")

manifest = (host / "Cargo.toml").read_text().split("[[example]]", 1)[0]
manifest = manifest.replace('default-run = "piulink-stream-host"', 'default-run = "config-audit"')
manifest = manifest.replace('path = ".."', 'path = ' + json.dumps(host.parent.as_posix()))
(work / "Cargo.toml").write_text(manifest + '\n[workspace]\n[[bin]]\nname="config-audit"\npath="src/main.rs"\n')
shutil.copy(host / "Cargo.lock", work)
src = work / "src"
src.mkdir()
shutil.copy(audit / "candidate.rs", src / "main.rs")
shutil.copy(host / "src/engine_config.rs", src)
build = run(args.cargo.resolve(), "build", "--locked", "--bin", "config-audit",
            "--message-format=json", stdout=subprocess.PIPE, text=True)
exe = next(event["executable"] for event in map(json.loads, build.stdout.splitlines()) if event.get("executable"))
shutil.copy(exe, work / "candidate.exe")

configs = {
    "empty": "",
    "simple": "capture = ddx\nstream_audio = off\nencoder = software\n",
    "comments": "# Full line\ncapture = wgc # Ending comment\n# encoder = invalid\nport = 47989\n",
    "duplicates": "capture = wgc\ncapture = ddx\nstream_audio=off\nstream_audio=on\n",
    "crlf": "capture = wgc\r\nlocale=zh_CN\r\n",
    "unknown": "arbitrary_option = C:\\temp\\stream.log\nhevc_mode=2\nav1_mode=3\n",
    "array": 'values = [1,2,[3,4]]\nvalue=ok\n',
    "multiline": 'global_prep_cmd = [\n  {"do":"begin","undo":"end"}\n]\nstream_audio=false\n',
    "mapping": 'dd_mode_remapping = {"mixed":[{"requested_fps":"60"}]}\n',
}
documents = {
    "empty": {},
    "omitted": {"null_setting": None, "empty_setting": "", "stream_audio": False},
    "display": {"output_name": "{03359fa9-133a-53b3-9115-3abcc2342abd}".lower(),
                "dd_configuration_option": "ensure_active", "dd_hdr_option": "auto"},
    "restart": {"capture": "ddx", "encoder": "software", "port": 47989, "stream_audio": "false"},
    "lists": {"keybindings": [1, 2, 3], "global_prep_cmd": [{"do": "echo # example", "undo": ""}]},
    "multiline": {"global_prep_cmd": '[\n  {"do":"begin","undo":"end"}\n]', "locale": "zh_CN"},
    "mapping": {"dd_mode_remapping": {"mixed": [], "resolution_only": [], "refresh_rate_only": []}},
    "unicode": {"sunshine_name": "串流", "custom_option": "🎮"},
}
inputs = {}
inputs.update({"read-" + name: {"config": text} for name, text in configs.items()})
inputs.update({"save-" + name: {"document": document} for name, document in documents.items()})
rows = []
for name, value in inputs.items():
    path = work / (name + ".json")
    path.write_text(json.dumps(value), encoding="utf-8")
    rows.append(json.dumps({"name": name, "args": [str(path)]}))
(work / "inputs.jsonl").write_text("\n".join(rows) + "\n", encoding="utf-8")
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "windows-host-engine-config",
    "--inputs", "inputs.jsonl", "--", "./original.exe")
report = work / "replay.json"
with report.open("w", encoding="utf-8") as output:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
result = json.loads(report.read_text())
if (result["passed"], result["total"], result["skipped"]) != (len(rows), len(rows), 0):
    raise RuntimeError(f"incomplete configuration replay at {report}")
print(f"{len(rows)} matching configuration cases at {report}")
