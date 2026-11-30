"""Replay the original Sunshine application cover selection on Windows."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("source", "json-include", "cxx", "cargo", "rust-anything", "output"):
        parser.add_argument("--" + key, type=Path, required=True)
    args = parser.parse_args()
    audit = Path(__file__).resolve().parent
    host = audit.parents[1]
    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="app-cover-", dir=args.output)).resolve()
    compiler = args.cxx.resolve()
    env = dict(os.environ, PATH=str(compiler.parent) + os.pathsep + os.environ["PATH"])

    def run(*command, **options):
        return subprocess.run(command, cwd=work, env=env, check=True, **options)

    def extract(file, begin, end):
        source = (args.source / "src" / file).read_text(encoding="utf-8")
        start = source.index(begin)
        return source[start:source.index(end, start)]

    (work / "validate.inc").write_text(extract("process.cpp",
        "  bool check_valid_png(", "  std::optional<std::string> calculate_sha256("), encoding="utf-8")
    for name, begin in (("index", "  bool check_app_index("), ("cover", "  void getCover(")):
        (work / f"{name}.inc").write_text(extract("confighttp.cpp", begin, "\n  /**"), encoding="utf-8")
    engine = work / "engine"
    asset_dir = (engine / "assets").as_posix()
    run(compiler, "-std=c++20", "-O2", "-static", f'-DSUNSHINE_ASSETS_DIR="{asset_dir}"', "-I", args.json_include.resolve(),
        "-iquote", work, audit / "original.cpp", "-o", "original.exe")

    src = work / "src"
    (src / "app_catalog").mkdir(parents=True)
    shutil.copyfile(audit / "candidate.rs", src / "main.rs")
    shutil.copyfile(host / "src/app_catalog/artwork.rs", src / "app_catalog/artwork.rs")
    shutil.copytree(host / "assets", work / "assets")
    (work / "Cargo.toml").write_text("""[package]
name = "app-cover-audit"
version = "0.0.0"
edition = "2021"

[workspace]

[dependencies]
anyhow = "1"
serde_json = "1"
""", encoding="utf-8")
    run(args.cargo.resolve(), "build", "--offline")
    shutil.copyfile(work / "target/debug/app-cover-audit.exe", work / "candidate.exe")

    (engine / "assets").mkdir(parents=True)
    png = b"\x89PNG\r\n\x1a\n"
    for name in ("box.png", "desktop.png", "steam.png", "custom.PNG"):
        (engine / "assets" / name).write_bytes(png + name.encode())
    (engine / "assets/invalid.png").write_bytes(b"not a PNG")
    (engine / "assets/short.png").write_bytes(png[:7])
    (engine / "assets/wrong.jpg").write_bytes(png)
    (engine / "assets/folder.png").mkdir()
    absolute = work / "external.png"
    absolute.write_bytes(png + b"outside the assets folder")
    default = {"apps": [{"name": "First", "image-path": "desktop.png"},
                        {"name": "Second", "image-path": "custom.PNG"}]}
    cases = {
        "index-first": (default, "0"),
        "index-second": (default, "1"),
        "index-leading-zero": (default, "00001"),
        "index-after-last": (default, "2"),
        "index-i32-limit": (default, "2147483647"),
        "index-overflow": (default, "2147483648"),
        "catalog-empty": ({"apps": []}, "0"),
        "catalog-malformed": ("{", "0"),
    }
    for label, value in {
        "missing-field": {},
        "empty-path": {"image-path": ""},
        "null-path": {"image-path": None},
        "non-string-path": {"image-path": 1},
        "builtin-box-explicit": {"image-path": "box.png"},
        "builtin-box-default-location": {"image-path": asset_dir + "/box.png"},
        "builtin-steam-legacy": {"image-path": "./assets/steam.png"},
        "missing-image": {"image-path": "missing.png"},
        "wrong-extension": {"image-path": "wrong.jpg"},
        "invalid-signature": {"image-path": "invalid.png"},
        "truncated-signature": {"image-path": "short.png"},
        "directory": {"image-path": "folder.png"},
        "absolute-image": {"image-path": str(absolute)},
    }.items():
        cases[label] = ({"apps": [{"name": "Application", **value}]}, "0")
    entries = []
    for name, (content, index) in cases.items():
        fixture = work / f"{name}.json"
        fixture.write_text(content if isinstance(content, str) else json.dumps(content), encoding="utf-8")
        entries.append(json.dumps({"name": name, "args": [str(fixture), index]}))
    (work / "inputs.jsonl").write_text("\n".join(entries) + "\n", encoding="utf-8")
    tool = args.rust_anything.resolve()
    run(tool, "app", "record", ".", "--no-traps", "--name", "windows-host-app-cover",
        "--inputs", "inputs.jsonl", "--", "./original.exe")
    with (work / "replay.json").open("w", encoding="utf-8") as output:
        run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
    report = json.loads((work / "replay.json").read_text(encoding="utf-8"))
    if (report["passed"], report["total"], report["skipped"]) != (len(cases), len(cases), 0):
        raise RuntimeError(f"Incomplete app cover replay at {work / 'replay.json'}")
    print(f"{len(cases)} matching app cover responses at {work / 'replay.json'}")


if __name__ == "__main__":
    main()
