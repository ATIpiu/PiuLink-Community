"""Compare the patched Sunshine profile loader and authenticated list response with Rust."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

parser = argparse.ArgumentParser()
for key in ("source", "json-include", "cxx", "cargo", "openssl", "rust-anything", "output"):
    parser.add_argument("--" + key, type=Path, required=True)
args = parser.parse_args()
audit = Path(__file__).resolve().parent
host = audit.parents[1]
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="paired-clients-", dir=args.output)).resolve()
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])

def run(*cmd, **kwargs):
    return subprocess.run(cmd, cwd=work, env=env, check=True, **kwargs)

def excerpt(text, start, end):
    first = text.index(start)
    return text[first:text.index(end, first)]

nv = (args.source / "src/nvhttp.cpp").read_text(encoding="utf8")
admin = (args.source / "src/confighttp.cpp").read_text(encoding="utf8")
for filename, contents in {
    "types.inc": excerpt(nv, "struct named_cert_t {", "// uniqueID, session"),
    "load.inc": excerpt(nv, 'auto root = tree.get_child("root");\n    client_t client;', "// Empty certificate chain"),
    "list.inc": excerpt(nv, "nlohmann::json get_all_clients() {", "void applist("),
    "response.inc": excerpt(admin, "const nlohmann::json named_certs = nvhttp::get_all_clients();", "send_response(response, output_tree);"),
}.items():
    (work / filename).write_text(contents, encoding="utf8")
run(args.cxx.resolve(), "-std=c++20", "-O1", "-static", "-I", args.json_include.resolve(),
    "-iquote", work, audit / "original.cpp", "-o", "original.exe")

# Use the exact Cargo-resolved crates and the production Rust functions.
manifest = (host / "Cargo.toml").read_text().replace('default-run = "piulink-stream-host"', 'default-run = "pairing-audit"')
(work / "Cargo.toml").write_text(manifest + '\n[workspace]\n[[bin]]\nname="pairing-audit"\npath="src/main.rs"\n')
shutil.copy(host / "Cargo.lock", work)
(work / "src").mkdir()
shutil.copy(audit / "candidate.rs", work / "src/main.rs")
shutil.copy(host / "src/paired_clients.rs", work / "src")
build = run(args.cargo.resolve(), "build", "--locked", "--bin", "pairing-audit", "--message-format=json",
            stdout=subprocess.PIPE, text=True)
executable = next(a["executable"] for a in map(json.loads, build.stdout.splitlines())
                  if a.get("target", {}).get("name") == "pairing-audit" and a.get("executable"))
shutil.copy(executable, work / "candidate.exe")

certs = []
for number in range(3):
    pem = work / f"public-{number}.pem"
    # Synthetic public certificates only. Discard the signing keys.
    (work / "openssl.cnf").write_text("[req]\ndistinguished_name=dn\n[dn]\n")
    run(args.openssl.resolve(), "req", "-new", "-x509", "-newkey", "rsa:2048", "-nodes",
        "-subj", f"/CN=fixture-{number}", "-config", "openssl.cnf", "-keyout", os.devnull,
        "-out", pem, stderr=subprocess.DEVNULL)
    certs.append(pem.read_text())

def device(index, **fields):
    return {"uuid": f"named-{index}", "name": f"设备 {index}", "cert": certs[index], **fields}

def fixture(name, root):
    path = work / (name + ".json")
    path.write_text(json.dumps({"root": {"uniqueid": "qa", **root}}), encoding="utf8")
    return path

cases = {"empty": {}, "boost-empty": {"devices": "", "named_devices": ""},
         "empty-certs": {"devices": [{"uniqueid": "a"}, {"uniqueid": "b", "certs": ""}]},
         "legacy": {"devices": [{"uniqueid": "a", "certs": certs[:2]}, {"uniqueid": "b", "certs": certs[2:]}]},
         "mixed": {"devices": [{"uniqueid": "a", "certs": certs[:2]}], "named_devices": [device(2, enabled=False)]},
         "named": {"named_devices": [device(2), device(0, enabled=False), device(1, enabled=True)]}}
for idx, value in enumerate((True, False, "true", "false", 1, 0, "1", "0")):
    cases[f"enabled-{idx}"] = {"named_devices": [device(0, enabled=value)]}
rows = [{"name": name, "args": [str(fixture(name, root))]} for name, root in cases.items()]
for exe in ("original.exe", "candidate.exe"):
    output = run(work / exe, work / "mixed.json", capture_output=True).stdout
    rows_out = json.loads(output)["named_certs"]
    assert len(rows_out) == 3 and rows_out[0] == {"name": "", "uuid": "imported-0", "enabled": True}
    assert rows_out[2] == {"name": "设备 2", "uuid": "named-2", "enabled": False}
(work / "inputs.jsonl").write_text("".join(json.dumps(r) + "\n" for r in rows))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "paired-clients", "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf8") as report:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=report)
result = json.loads((work / "replay.json").read_text())
if result["passed"] != len(rows) or result["total"] != len(rows) or result["skipped"]:
    raise RuntimeError("incomplete paired client replay")

# Intentional differences: do not create another identity for a previously named certificate
# or grant access on an unrecognised enabled value.
extra = fixture("overlap", {"devices": [{"uniqueid": "a", "certs": [certs[0], certs[1], certs[0]]}],
    "named_devices": [device(0, enabled=False), device(2, enabled="invalid")]})
safe = json.loads(run(work / "candidate.exe", extra, capture_output=True).stdout)["named_certs"]
assert [(c["uuid"], c["enabled"]) for c in safe] == [("imported-0", True), ("named-0", False), ("named-2", False)]
print(work / "replay.json")
