"""Record pinned Qt host selection and replay the production Rust adapter using RustAnything."""
import argparse
import json
import os
from pathlib import Path
import subprocess


UPSTREAM = "f786e94c7b2f943e24e65d7d74deb539b827fc84"


def method(source, signature):
    start = source.index(signature)
    end = source.index("\n}", start)
    return source[start:end + 2]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("source", "qt", "vcvars", "rustc", "rust-anything", "out"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    audit = Path(__file__).resolve().parent
    engine = audit.parents[1]
    portable = engine.parents[2] / "engines/rust/integration/portable"
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    tree = out / "qt-selection-source"
    backend = tree / "app/backend"
    backend.mkdir(parents=True, exist_ok=True)
    subprocess.run(["git", "init", "-q", tree], check=True)
    files = ("nvaddress.cpp", "nvaddress.h", "nvcomputer.cpp", "computerseeker.cpp", "computerseeker.h")
    for name in files:
        data = subprocess.check_output(["git", "-C", args.source.resolve(), "show", f"{UPSTREAM}:app/backend/{name}"])
        (backend / name).write_bytes(data)

    qt = args.qt.resolve()
    vcvars = args.vcvars.resolve()
    rust = args.rustc.resolve()
    anything = args.rust_anything.resolve()
    env = dict(os.environ, PATH=os.pathsep.join((str(qt / "bin"), str(anything.parent), os.environ["PATH"])))
    def compile_driver(candidate):
        mode = "candidate" if candidate else "original"
        source = (backend / "computerseeker.cpp").read_text(encoding="utf-8")
        definitions = [method((backend / "nvcomputer.cpp").read_text(encoding="utf-8"), "QVector<NvAddress> NvComputer::uniqueAddresses")]
        if candidate:
            definitions.append(method(source, "static PiuLinkHostText hostText("))
        definitions.append(method(source, ("quint8" if candidate else "bool") + " ComputerSeeker::matchComputer"))
        (out / "methods.inc").write_text("\n\n".join(definitions), encoding="utf-8")
        flags = ["/nologo", "/std:c++17", "/Zc:__cplusplus", "/permissive-", "/utf-8", "/EHsc", "/MD", "/O2", "/DQT_NO_DEBUG",
                 "/I" + str(backend), "/I" + str(out), "/I" + str(qt / "include"),
                 "/I" + str(qt / "include/QtCore"), "/I" + str(qt / "include/QtNetwork")]
        if candidate:
            subprocess.run([rust, "--edition=2021", "-O", "--crate-type=cdylib", portable / "client_host.rs",
                            "-o", "hostselection.dll"], cwd=out, env=env, check=True)
            flags += ["/DRUST_CANDIDATE", "/I" + str(portable), "hostselection.dll.lib"]
        flags += [str(audit / "driver.cpp"), str(backend / "nvaddress.cpp"), "/Fe:" + mode + ".exe",
                  "/link", "/LIBPATH:" + str(qt / "lib"), "Qt6Core.lib", "Qt6Network.lib"]
        cmd = f'call "{vcvars}" amd64 >nul && ' + subprocess.list2cmdline(["cl.exe", *flags])
        (out / "compile.cmd").write_text("@echo off\n" + cmd + "\n", encoding="utf-8")
        subprocess.run(["cmd.exe", "/d", "/c", "compile.cmd"], cwd=out, env=env, check=True)

    compile_driver(False)
    patches = json.loads((engine / "upstream.json").read_text(encoding="utf-8"))["patches"]
    for patch in patches:
        subprocess.run(["git", "-C", tree, "apply", "--allow-empty",
                        *["--include=app/backend/" + name for name in files], engine / patch], check=True)
        if Path(patch).name.startswith("0026-"):
            break
    compile_driver(True)
    queries = ["aaaa-bbbb", "AAAA-BBBB", "台式机-ä", "台式机-Ä", "other", "localhost",
               "LOCALHOST:47989", "localhost:53419", "localhost:65535", "fe80::1%7",
               "[fe80::1%7]:47989", "[fe80::1%8]:47989", "[fe80::1%8]:53419",
               "::ffff:192.0.2.7", "[::ffff:192.0.2.7]:47989", "[::1]:47989"]
    cases = [{"name": f"routes-{i}-query-{j}", "args": [str(i), q.encode().hex()]}
             for i in range(4) for j, q in enumerate(queries)]
    (out / "inputs.jsonl").write_text("".join(json.dumps(case) + "\n" for case in cases), encoding="utf-8")
    subprocess.run([anything, "app", "record", ".", "--no-traps", "--name", "qt-host-selection",
                    "--inputs", "inputs.jsonl", "--", "./original.exe"], cwd=out, env=env, check=True)
    replay = subprocess.check_output([anything, "app", "replay", ".", "--build", "./candidate.exe", "--json"],
                                     cwd=out, env=env)
    (out / "replay.json").write_bytes(replay)
    result = json.loads(replay)
    if (result["passed"], result["total"], result["skipped"]) != (len(cases), len(cases), 0):
        raise RuntimeError("Incomplete Qt/Rust host selection replay; inspect replay.json")
    print(f"{len(cases)} host selection cases matched")


if __name__ == "__main__":
    main()
