"""Build the pinned Win32 reference and the production Rust process shutdown probe."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess

parser = argparse.ArgumentParser(description=__doc__)
for name in ("sunshine", "cxx", "cargo", "out"):
    parser.add_argument("--" + name, type=Path, required=True)
args = parser.parse_args()
here = Path(__file__).resolve().parent
host = here.parents[1]
out = args.out.resolve()
out.mkdir(parents=True, exist_ok=True)
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])

def run(*cmd, **kwargs):
    return subprocess.run(cmd, check=True, cwd=out, env=env, **kwargs)

def pinned(file):
    revision = "14ffa6fdaa53f7b51512be2b3d24f3939695403c"
    return run("git", "-C", args.sunshine.resolve(), "show", revision + ":" + file,
               capture_output=True, encoding="utf-8").stdout

win = pinned("src/platform/windows/misc.cpp")
start = win.index("  struct enum_wnd_context_t")
end = win.index("  SOCKADDR_IN to_sockaddr", start)
(out / "windows.inc").write_text(win[start:end], encoding="utf-8")
src = pinned("src/process.cpp")
start = src.index("  void terminate_process_group")
end = src.index("  boost::filesystem::path find_working_directory", start)
(out / "terminate.inc").write_text(src[start:end], encoding="utf-8")
run(args.cxx.resolve(), "-std=c++20", "-static", "-O2", "-mwindows", here / "window.cpp",
    "-o", "window.exe", "-luser32")
run(args.cxx.resolve(), "-std=c++20", "-static", "-O2", "-iquote", out,
    here / "original.cpp", "-o", "original.exe", "-lboost_filesystem-mt", "-luser32", "-lshell32", "-lws2_32")
deps = [line for line in (host / "Cargo.toml").read_text().splitlines()
        if line.startswith(("windows-sys =", "anyhow ="))]
(out / "Cargo.toml").write_text('[package]\nname="close-probe"\nversion="0.1.0"\nedition="2021"\n'
                               '[[bin]]\nname="candidate"\npath="main.rs"\n[dependencies]\n'
                               + "\n".join(deps) + "\n")
(out / "main.rs").write_text(f'#[path=r"{host / "src/app_process.rs"}"] mod app_process;\n'
                            f'include!(r"{here / "candidate.rs"}");\n')
run(args.cargo.resolve(), "build", "--release", "--offline")
shutil.copyfile(out / "target/release/candidate.exe", out / "candidate.exe")
rows = [{"name": f"{mode}-{timeout}", "args": [mode, str(timeout)]}
        for mode, timeout in [("normal", 1), ("filtered", 1), ("ignore", 1), ("normal", 0),
                              ("windowless", 1), ("descendant", 1)]]
(out / "inputs.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows))
