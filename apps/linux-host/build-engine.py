"""Build the unified pure-Rust Linux Host streaming engine (piulink-stream-host)."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("payload", type=Path, help="output directory for staged Linux Host binaries")
    parser.add_argument("--target", type=str, default="", help="optional Rust target triple")
    args = parser.parse_args()

    repo_root = Path(__file__).resolve().parents[2]
    manifest = repo_root / "engines" / "rust" / "host" / "Cargo.toml"
    cargo = shutil.which("cargo") or str(Path.home() / ".cargo" / "bin" / "cargo")

    cmd = [cargo, "build", "--locked", "--release", "--manifest-path", str(manifest), "--bin", "piulink-stream-host"]
    if args.target:
        cmd += ["--target", args.target]
    subprocess.run(cmd, check=True)

    target_root = repo_root / "engines" / "rust" / "host" / "target"
    built = (
        target_root / args.target / "release" / "piulink-stream-host"
        if args.target
        else target_root / "release" / "piulink-stream-host"
    )
    payload = args.payload.resolve()
    payload.mkdir(parents=True, exist_ok=True)
    shutil.copy2(built, payload / "piulink-stream-host")
    os.chmod(payload / "piulink-stream-host", 0o755)
    print(f"Staged unified Linux Rust Host engine at {payload / 'piulink-stream-host'}")


if __name__ == "__main__":
    main()
