"""Record and replay the original Sunshine application catalog mutations."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


parser = argparse.ArgumentParser(description=__doc__)
for field in ("source", "json-include", "cxx", "cargo", "rust-anything", "output"):
    parser.add_argument("--" + field, type=Path, required=True)
args = parser.parse_args()
audit = Path(__file__).resolve().parent
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="app-catalog-changes-", dir=args.output)).resolve()
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])


def run(*command, **options):
    return subprocess.run(command, cwd=work, env=env, check=True, **options)


def extract(start, end, function):
    begin = native.index(start, native.index(function))
    return native[begin:native.index(end, begin)]


native = (args.source / "src/confighttp.cpp").read_text(encoding="utf-8")
(work / "save.inc").write_text(extract('      if (input_tree["prep-cmd"].empty())', "      file_handler::write_file", "  void saveApp("))
(work / "delete.inc").write_text(extract("      for (size_t i = 0; i < apps.size(); ++i)", "      file_handler::write_file", "  void deleteApp("))
run(args.cxx.resolve(), "-std=c++20", "-O2", "-DNDEBUG", "-static", "-I", args.json_include.resolve(), "-iquote", work,
    audit / "original_changes.cpp", "-o", "original.exe")
src = work / "src"
src.mkdir()
shutil.copy(audit / "candidate_changes.rs", src / "main.rs")
shutil.copy(audit.parents[1] / "src/app_catalog/changes.rs", src)
(work / "Cargo.toml").write_text("""[package]
name = "catalog-changes-replay"
version = "0.0.0"
edition = "2021"

[workspace]

[dependencies]
anyhow = "1"
serde_json = { version = "1", features = ["raw_value"] }
""")
run(args.cargo.resolve(), "build", "--offline")
shutil.copy(work / "target/debug/catalog-changes-replay.exe", work / "candidate.exe")

default = {"env": {"Z": "first", "A": "$(Z) second"}, "custom": {"order": [2, 1]},
           "apps": [{"name": "Zulu", "custom": True}, {"name": "Alpha", "cmd": "demo"}, {"name": "Omega"}]}
empty = {**default, "apps": []}
cases = {}


def save(label, catalog=default, **new):
    cases[label] = {"catalog": json.dumps(catalog), "save": new}


save("append", index=-1, name="Middle")
save("append-first", empty, index=-1, name="Only application")
save("append-utf8", index=-1, name="串流 & Desktop", **{"extra": {"raw": 42}})
save("replace-sort", index=0, name="Beta")
save("replace-last", index=2, name="Aardvark", cmd="test")
save("duplicate-title", index=-1, name="Alpha")
save("missing-index", name="Rejected")
save("wrong-index-type", index="1", name="Rejected")
save("missing-title", index=0)
for value in ([], {}, None, "", ["command"]):
    save(f"optional-lists-{len(cases)}", index=-1, name="Optional fields",
         **{"prep-cmd": value, "detached": value})
for index in (0, 1, 2, 3, 500):
    cases[f"delete-{index}"] = {"catalog": json.dumps(default), "delete": index}
cases["delete-last"] = {"catalog": json.dumps({**default, "apps": [{"name": "Only"}]}), "delete": 0}
cases["delete-empty"] = {"catalog": json.dumps(empty), "delete": 0}
cases["malformed-catalog"] = {"catalog": "{", "delete": 0}
cases["malformed-save"] = {"catalog": json.dumps(default), "save": [1, 2]}

inputs = []
for name, value in cases.items():
    fixture = work / (name + ".json")
    fixture.write_text(json.dumps(value), encoding="utf-8")
    inputs.append(json.dumps({"name": name, "args": [str(fixture)]}))
(work / "inputs.jsonl").write_text("\n".join(inputs) + "\n", encoding="utf-8")
rust_anything = args.rust_anything.resolve()
run(rust_anything, "app", "record", ".", "--no-traps", "--name", "windows-host-app-catalog-changes",
    "--inputs", "inputs.jsonl", "--", "./original.exe")
report = work / "replay.json"
with report.open("w", encoding="utf-8") as output:
    run(rust_anything, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
result = json.loads(report.read_text())
if (result["passed"], result["total"], result["skipped"]) != (len(cases), len(cases), 0):
    raise RuntimeError(f"incomplete catalog mutation replay at {report}")
print(f"{len(cases)} matching catalog mutation cases at {report}")
