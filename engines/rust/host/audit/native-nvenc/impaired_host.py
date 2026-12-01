"""Build an isolated Host that omits complete encrypted video frames for LAN receiver QA."""
import argparse
from pathlib import Path
import shutil
import subprocess
import tempfile

p = argparse.ArgumentParser()
for name in ("cargo", "runtime", "output"):
    p.add_argument("--" + name, type=Path, required=True)
args = p.parse_args()
root = Path(__file__).resolve().parents[3]
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="rfi-wire-", dir=args.output)).resolve()
copy = work / "rust"
shutil.copytree(root, copy, ignore=shutil.ignore_patterns("target", ".git"))
media = copy / "host/src/media.rs"
source = media.read_text(encoding="utf-8")
def replace(old, new):
    global source
    assert source.count(old) == 1, old
    source = source.replace(old, new)
replace("crate::network_send::send(sock, self.source, to, batch)?;",
        "if self.frame != 128 && !(233..=241).contains(&self.frame) {"
        "crate::network_send::send(sock, self.source, to, batch)?; }")
replace("let idr = frame.key;", '''let idr = frame.key;
        if self.frame == 128 || (233..=241).contains(&self.frame) {
            eprintln!("QA omitted {}", self.frame);
        }
        if idr || frame.recovered {
            eprintln!("QA picture {} {}", self.frame, if idr { "IDR" } else { "RFI" });
        }''')
replace("refresh.invalidate(first, last)", '{ eprintln!("QA range {first} {last}"); refresh.invalidate(first, last); }')
replace("Some(VideoRequest::Keyframe) => {", 'Some(VideoRequest::Keyframe) => { eprintln!("QA request IDR");')
media.write_text(source, encoding="utf-8")
target = args.output.resolve() / "rfi-cargo-target"
subprocess.run([args.cargo.resolve(), "build", "--locked", "--release", "--target-dir", target,
                "--manifest-path", copy / "host/Cargo.toml", "--bin", "piulink-stream-host"], check=True)
runtime = work / "runtime"
shutil.copytree(args.runtime.resolve(), runtime)
shutil.copyfile(target / "release/piulink-stream-host.exe", runtime / "piulink-stream-host.exe")
print(runtime / "piulink-stream-host.exe", flush=True)
