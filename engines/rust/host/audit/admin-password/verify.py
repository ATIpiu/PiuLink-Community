"""Replay pinned Sunshine's authenticated password changes on Windows."""

import argparse
from itertools import product
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def section(source, start, end):
    first = source.index(start)
    return source[first:source.index(end, first)]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("source", "cxx", "cargo", "rust-anything", "output"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    here = Path(__file__).resolve().parent
    host = here.parents[1]
    native = args.source / "src"
    http = (native / "confighttp.cpp").read_text(encoding="utf-8")
    auth = (native / "httpcommon.cpp").read_text(encoding="utf-8")
    utility = (native / "utility.h").read_text(encoding="utf-8")
    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="password-", dir=args.output)).resolve()

    def write(name, data):
        (work / name).write_text(data, encoding="utf-8")

    def run(*cmd, **kwargs):
        return subprocess.run(cmd, cwd=work, check=True, **kwargs)

    hex_template = section(utility, "  template<class T>\n  class Hex", "  template<typename T>\n  std::string log_hex")
    save = section(auth, "  int save_user_creds(", "  bool user_creds_exist(")
    reload = section(auth, "  int reload_user_creds(const std::string &file) {", "  int create_creds(")
    content_type = section(http, "  bool check_content_type(", "\n  /**")
    change = section(http, "  void savePassword(", "\n  /**")
    write("original.inc", "namespace util {\n" + hex_template + "}\nnamespace http {\n"
          + save.replace("bool run_our_mouth)", "bool run_our_mouth = false)")
          + reload + "}\n" + content_type + "\n" + change)
    run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", work, "-o", "original.exe",
        here / "original.cpp", "-lbcrypt",
        env=dict(os.environ, PATH=f"{args.cxx.resolve().parent}{os.pathsep}{os.environ['PATH']}"))

    source = (host / "src/admin_password.rs").as_posix()
    candidate = (here / "candidate.rs").as_posix()
    write("main.rs", f'mod password {{ include!(r"{source}"); }}\ninclude!(r"{candidate}");\n')
    deps = "\n".join(line for line in (host / "Cargo.toml").read_text(encoding="utf-8").splitlines()
                     if line.startswith(("anyhow =", "hex =", "serde =", "serde_json =", "sha2 =", "subtle =", "zeroize =")))
    write("Cargo.toml", '[package]\nname = "candidate"\nversion = "0.1.0"\nedition = "2021"\n'
          '[[bin]]\nname = "candidate"\npath = "main.rs"\n[dependencies]\n' + deps + "\n")
    run(args.cargo.resolve(), "build", "--offline", "--release")
    shutil.copy2(work / "target/release/candidate.exe", work)

    cases = []
    for media, user, new_user, current, (password, confirm) in product(
            ("application/json", " Application/JSON; charset=utf-8 ", "text/plain", "none"),
            ("qa", "QA", "other", ""), ("next", ""), ("prior:pass", "incorrect"),
            (("fresh-secret", "fresh-secret"), ("", ""), ("fresh-secret", "other"))):
        body = dict(currentUsername=user, newUsername=new_user, currentPassword=current,
                    newPassword=password, confirmNewPassword=confirm)
        cases.append([media, json.dumps(body)])
    for body in (
        {},
        dict(currentUsername="qa", currentPassword="prior:pass", newPassword="新:pass", confirmNewPassword="新:pass"),
        dict(currentUsername="qa", currentPassword="prior:pass", newUsername="测试", newPassword="mix", confirmNewPassword="mix"),
    ):
        cases.append(["application/json", json.dumps(body)])
    write("inputs.jsonl", "".join(json.dumps({"name": f"password-{i}", "args": case}) + "\n"
                                 for i, case in enumerate(cases)))
    tool = args.rust_anything.resolve()
    run(tool, "app", "record", ".", "--no-traps", "--name", "windows-host-admin-password",
        "--inputs", "inputs.jsonl", "--", "./original.exe")
    report = work / "replay.json"
    with report.open("w", encoding="utf-8") as output:
        run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
    result = json.loads(report.read_text(encoding="utf-8"))
    counts = result["passed"], result["total"], result["skipped"]
    assert counts == (len(cases), len(cases), 0), (counts, report)
    print(f"{len(cases)} matching native Windows password traces at {report}")


if __name__ == "__main__":
    main()
