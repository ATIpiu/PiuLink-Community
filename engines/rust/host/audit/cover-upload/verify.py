"""Compare Sunshine's cover-upload responses over isolated PNG and URL fixtures."""
import argparse
import base64
import json
import os
from pathlib import Path
import runpy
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
    work = Path(tempfile.mkdtemp(prefix="cover-upload-", dir=args.output)).resolve()
    compiler = args.cxx.resolve()
    env = dict(os.environ, PATH=str(compiler.parent) + os.pathsep + os.environ["PATH"])

    def run(*command, **options):
        return subprocess.run(command, cwd=work, env=env, check=True, **options)

    def write(name, data):
        (work / name).write_text(data, encoding="utf-8")

    def extract(file, begin, end):
        source = (args.source / "src" / file).read_text(encoding="utf-8")
        start = source.index(begin)
        return source[start:source.index(end, start + len(begin))]

    write("upload.inc", extract("confighttp.cpp", "  void send_response(", "\n  /**")
          + extract("confighttp.cpp", "  void bad_request(", "\n  /**")
          + extract("confighttp.cpp", "  void uploadCover(", "\n  /**"))
    write("url.inc", extract("httpcommon.cpp", "  std::string url_escape(", "}  // namespace http"))
    run(compiler, "-std=c++20", "-O2", "-static-libgcc", "-static-libstdc++",
        "-I", args.json_include.resolve(), "-I", args.source.resolve() / "third-party/Simple-Web-Server",
        "-iquote", work, audit / "original.cpp", "-lcurl", "-lcrypto", "-o", "original.exe")

    src = work / "src/app_catalog"
    src.mkdir(parents=True)
    shutil.copyfile(host / "src/app_catalog/artwork.rs", src / "artwork.rs")
    shutil.copytree(host / "src/app_catalog/cover_upload", src / "cover_upload")
    code = (host / "src/app_catalog/cover_upload.rs").read_text(encoding="utf-8")
    (src / "cover_upload.rs").write_text(
        code + (audit / "candidate.rs").read_text(encoding="utf-8"), encoding="utf-8")
    shutil.copytree(host / "assets", work / "assets")
    write("src/main.rs", """#[path = "app_catalog/artwork.rs"] mod artwork;
#[path = "app_catalog/cover_upload.rs"] mod cover_upload;
fn main() { cover_upload::replay(); }
""")
    write("Cargo.toml", """[package]
name = "cover-upload-audit"
version = "0.0.0"
edition = "2021"

[workspace]

[dependencies]
anyhow = "1"
base64ct = { version = "1", features = ["alloc"] }
serde_json = "1"
tempfile = "3"
windows-sys = { version = "0.61", features = ["Win32_Networking_WinHttp", "Win32_Storage_FileSystem"] }
""")
    run(args.cargo.resolve(), "build", "--offline")
    shutil.copyfile(work / "target/debug/cover-upload-audit.exe", work / "candidate.exe")
    png = runpy.run_path(str(audit / "wire_test.py"))["fixture_png"](b"\xff\0\0")
    (work / "download.png").write_bytes(png)
    img = base64.b64encode(png).decode()
    igdb = "https://images.igdb.com/igdb/image/upload/t_cover_big_2x/example.png"
    rows = []
    for name, body, download in [
        ("inline-simple", {"key": "example", "data": img}, "fail"),
        ("inline-percent-escape", {"key": "a + b/屏幕", "data": img}, "fail"),
        ("inline-url-empty", {"key": "example", "url": "", "data": img}, "fail"),
        ("missing-key", {"data": img}, "fail"),
        ("explicit-empty-key", {"key": "", "url": igdb}, "fail"),
        ("wrong-provider", {"key": "example", "url": "https://example.invalid/image.png"}, "fail"),
        ("cdn-success", {"key": "igdb_1234", "url": igdb}, str(work / "download.png")),
        ("cdn-failure", {"key": "example", "url": igdb}, "fail"),
    ]:
        request = work / f"{name}.json"
        request.write_text(json.dumps(body), encoding="utf-8")
        fixture = work / name
        if name == "cdn-failure":
            for runtime in ("original", "rust"):
                covers = fixture / runtime / "covers"
                covers.mkdir(parents=True)
                (covers / "example.png").write_bytes(png)
        rows.append({"name": name, "args": [str(fixture), str(request), download]})
    write("inputs.jsonl", "".join(json.dumps(row) + "\n" for row in rows))
    tool = args.rust_anything.resolve()
    run(tool, "app", "record", ".", "--no-traps", "--name", "windows-cover-upload",
        "--inputs", "inputs.jsonl", "--", "./original.exe")
    report = work / "replay.json"
    with report.open("w", encoding="utf-8") as output:
        run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
    result = json.loads(report.read_text(encoding="utf-8"))
    assert (result["passed"], result["total"], result["skipped"]) == (len(rows), len(rows), 0), report

    assert (work / "inline-simple/original/covers/example.png").read_bytes() == png.replace(b"\n", b"\r\n")
    assert (work / "inline-simple/rust/covers/example.png").read_bytes() == png
    assert (work / "cdn-success/rust/covers/igdb_1234.png").read_bytes() == png
    failed = work / "cdn-failure"
    assert (failed / "original/covers/example.png").read_bytes() == b""
    assert (failed / "rust/covers/example.png").read_bytes() == png
    print(f"{len(rows)} matching upload responses; Rust preserves the prior PNG on download failure: {report}")


if __name__ == "__main__":
    main()
