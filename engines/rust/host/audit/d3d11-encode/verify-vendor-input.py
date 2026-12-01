"""Replay Sunshine's actual Windows 4:2:0 platform formats against Host command construction."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

PIN = "14ffa6fdaa53f7b51512be2b3d24f3939695403c"
parser = argparse.ArgumentParser()
for name in ("sunshine", "cxx", "rustc", "rust-anything", "output"):
    parser.add_argument("--" + name, type=Path, required=True)
args = parser.parse_args()
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="vendor-input-", dir=args.output)).resolve()
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])


def run(*command, **options):
    return subprocess.run(command, check=True, cwd=work, env=env, **options)


upstream = run("git", "-C", args.sunshine.resolve(), "show", PIN + ":src/video.cpp",
               capture_output=True, text=True).stdout
tables = []
for name in ("quicksync", "amdvce"):
    table = re.search(r"encoder_t " + name +
                      r"\s*\{.*?make_unique<encoder_platform_formats_avcodec>\((.*?)dxgi_init_avcodec_",
                      upstream, re.S).group(1)
    formats = re.findall(r"\bAV_(?:HWDEVICE_TYPE|PIX_FMT)_([A-Z0-9]+)", table)
    assert len(formats) == 7, table
    tables.append("{" + ", ".join(json.dumps(v.lower()) for v in formats) + "}")
(work / "original.cpp").write_text("""
#include <iostream>
#include <string_view>
int main(int argc, char **argv) {
    if (argc != 3) return 1;
    const char *formats[][7] = {""" + ",".join(tables) + """};
    auto row = formats[std::string_view(argv[1]) == "qsv" ? 0 : 1];
    std::cout << row[0] << " " << row[1] << " " << row[2] << " "
              << row[std::string_view(argv[2]) == "8" ? 3 : 4] << '\\n';
}
""", encoding="utf-8")
src = Path(__file__).resolve().parents[2] / "src"
rust = "".join(f'#[path = "{(src / file).as_posix()}"] mod {name};\n' for file, name in [
    ("codec_support.rs", "codec_support"), ("encoder_policy.rs", "encoder_policy"),
    ("codec/vendor_frames.rs", "vendor_frames"),
])
codec = (src / "codec.rs").read_text(encoding="utf-8")
rust += re.search(r"pub fn pixel_format\(.*?\n\}", codec, re.S).group(0)
rust += r'''
fn main() {
    use encoder_policy::Backend;
    use std::process::Command;
    let args: Vec<_> = std::env::args().collect();
    let vendor = match args[1].as_str() { "qsv" => Backend::QuickSync, "amf" => Backend::AmdVce, _ => panic!() };
    let input = vendor_frames::VendorFrames::for_backend(vendor).unwrap();
    let mut command = Command::new("ffmpeg");
    input.device(&mut command);
    input.upload(&mut command);
    let flags: Vec<_> = command.get_args().map(|value| value.to_str().unwrap()).collect();
    if args.get(3).is_some_and(|mode| mode == "--args") {
        for flag in flags { println!("{flag}"); }
        return;
    }
    let mut devices = flags.windows(2).filter(|pair| pair[0] == "-init_hw_device")
        .map(|pair| pair[1].split('=').next().unwrap());
    let hardware = flags.windows(2).find(|pair| pair[0] == "-pix_fmt").unwrap()[1]
        .strip_prefix('+').unwrap();
    let software = pixel_format(args[2] == "10", false).trim_end_matches("le");
    println!("{} {} {hardware} {software}", devices.next().unwrap(), devices.next().unwrap_or("none"));
}
'''
(work / "candidate.rs").write_text(rust, encoding="utf-8")
run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "original.cpp", "-o", "original.exe")
run(args.rustc.resolve(), "--edition=2021", "-A", "dead_code", "candidate.rs", "-o", "candidate.exe")
rows = [dict(name=f"{encoder}-{bits}", args=[encoder, bits])
        for encoder in ("qsv", "amf") for bits in ("8", "10")]
(work / "cases.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows), encoding="utf-8")
run(args.rust_anything.resolve(), "app", "record", ".", "--no-traps", "--name", "vendor-input",
    "--inputs", "cases.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as out:
    run(args.rust_anything.resolve(), "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=out)
report = json.loads((work / "replay.json").read_text(encoding="utf-8"))
assert (report["passed"], report["total"], report["skipped"]) == (4, 4, 0), report
print(work)
