"""Relink the original Qt release objects, substituting only the SDP offer translation unit."""
import argparse
import hashlib
import re
import subprocess
from pathlib import Path


def makevar(text, name):
    return re.search(rf"^{name}\s*=\s*(.*?)\s*$", text, re.MULTILINE)[1]


def response(path, text):
    path.write_text(text, encoding="utf-8")
    return f"@{path}"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("qmake_release", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--installed-sha256", required=True)
    args = parser.parse_args()
    build, out = args.qmake_release.resolve(), args.output.resolve()
    app, common = build / "app", build / "moonlight-common-c"
    original = app / "release/Moonlight.exe"
    if hashlib.sha256(original.read_bytes()).hexdigest() != args.installed_sha256.lower():
        raise ValueError("Qt reference binary differs from the installed executable")
    out.mkdir(parents=True, exist_ok=True)
    cpp = Path(__file__).resolve().with_name("long-duration-offer.c")
    obj = out / "diagnostic-offer.obj"
    common_make = (common / "Makefile.Release").read_text()
    flags = makevar(common_make, "CFLAGS").replace("$(DEFINES)", makevar(common_make, "DEFINES"))
    flags = re.sub(r"/Fd\S+", lambda _: f'/Fd"{out / "compile.pdb"}"', flags)
    cc = f'{flags} {makevar(common_make, "INCPATH")} /c "{cpp}" /Fo"{obj}"'
    subprocess.run(["cl", response(out / "compile.rsp", cc)], cwd=common, check=True)
    app_make = (app / "Makefile.Release").read_text()
    link_inputs = app_make.split("$(LINKER) $(LFLAGS) /OUT:$(DESTDIR_TARGET) @<<\n", 1)[1].split("\n<<", 1)[0]
    link_inputs = link_inputs.replace("$(LIBS)", makevar(app_make, "LIBS"))
    if "$(" in link_inputs:
        raise ValueError("unexpanded input in qmake link response")
    exe = out / "PiuLink-Stream.exe"
    link = f'{makevar(app_make, "LFLAGS")} /OUT:"{exe}" /PDB:"{out / "diagnostic.pdb"}" /IMPLIB:"{out / "diagnostic.lib"}" "{obj}"\n{link_inputs}'
    subprocess.run(["link", response(out / "link.rsp", link)], cwd=app, check=True)
    print(f"{exe} {hashlib.sha256(exe.read_bytes()).hexdigest()}")


if __name__ == "__main__":
    main()
