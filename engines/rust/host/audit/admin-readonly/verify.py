"""Replay the original Sunshine locale and ViGEmBus status handlers on Windows."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("source", "json-include", "cxx", "windres", "cargo", "rust-anything", "output"):
        parser.add_argument("--" + key, type=Path, required=True)
    args = parser.parse_args()
    audit = Path(__file__).resolve().parent
    host = audit.parents[1]
    args.output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="admin-readonly-", dir=args.output)).resolve()
    compiler = args.cxx.resolve()
    env = dict(os.environ, PATH=str(compiler.parent) + os.pathsep + os.environ["PATH"])

    def run(*command, **options):
        return subprocess.run(command, cwd=work, env=env, check=True, **options)

    def write(name, data):
        (work / name).write_text(data, encoding="utf-8")

    def extract(source, begin, end):
        start = source.index(begin)
        return source[start:source.index(end, start + len(begin))]

    config = (args.source / "src/config.cpp").read_text(encoding="utf-8")
    http = (args.source / "src/confighttp.cpp").read_text(encoding="utf-8")
    misc = (args.source / "src/platform/windows/misc.cpp").read_text(encoding="utf-8")
    cmake = (args.source / "cmake/compile_definitions/windows.cmake").read_text(encoding="utf-8")
    packaged = re.search(r'set\(VIGEMBUS_PACKAGED_V "([\d.]+)"\)', cmake)[1] + ".0"
    defaults = re.search(r'(".*?"),  // locale', config)[1]
    locale_options = extract(config, '    string_restricted_f(vars, "locale",', '    std::string log_level_string;')
    write("configuration.inc", extract(config, "  bool endline(char ch)", "  void string_list_f("))
    write("apply_locale.inc", "config::sunshine.locale = " + defaults + ";\n" + locale_options)
    write("version.inc", extract(misc, "  bool getFileVersionInfo(", "  std::string resolve_render_device("))
    write("locale.inc", extract(http, "  void getLocale(", "\n  /**"))
    write("vigembus.inc", extract(http, "  void getViGEmBusStatus(", "\n  /**"))
    run(compiler, "-std=c++20", "-O2", "-static", f'-DVIGEMBUS_PACKAGED_VERSION="{packaged}"',
        "-I", args.json_include.resolve(), "-iquote", work, audit / "original.cpp", "-lversion",
        "-o", "original.exe")

    src = work / "src"
    src.mkdir()
    shutil.copyfile(audit / "candidate.rs", src / "main.rs")
    for name in ("engine_config.rs", "vigembus_status.rs"):
        shutil.copyfile(host / "src" / name, src / name)
    manifest = (host / "Cargo.toml").read_text(encoding="utf-8")
    dependency = next(line for line in manifest.splitlines() if line.startswith("windows-sys = "))
    version = re.search(r'version = "([^"]+)"', dependency)[1]
    write("Cargo.toml", f"""[package]
name = "admin-readonly-audit"
version = "0.0.0"
edition = "2021"

[workspace]

[dependencies]
anyhow = "1"
serde_json = "1"
windows-sys = {{ version = "{version}", features = ["Win32_Storage_FileSystem"] }}
""")
    run(args.cargo.resolve(), "build", "--offline")
    shutil.copyfile(work / "target/debug/admin-readonly-audit.exe", work / "candidate.exe")

    cases = []

    def case(name, mode, fixture):
        cases.append({"name": name, "args": [mode, str(fixture)]})

    supported = re.findall(r'"([^"]+)"sv', locale_options)
    locales = {f"locale-{locale}": f"locale = {locale}\n" for locale in supported}
    locales.update({
        "locale-empty-profile": "",
        "locale-missing-option": "other = zh\n",
        "locale-empty-value": "locale =\n",
        "locale-unsupported": "locale = xx-YY\n",
        "locale-case": "locale = ZH\n",
        "locale-duplicate": "locale = fr\nlocale = zh\n",
        "locale-spaces": "  locale\t =   zh\r\n",
        "locale-trailing-space": "locale = zh \n",
        "locale-inline-comment": "locale = zh#comment\n",
        "locale-space-before-comment": "locale = zh #comment\n",
    })
    for name, contents in locales.items():
        fixture = work / f"{name}.conf"
        fixture.write_bytes(contents.encode("utf-8"))
        case(name, "locale", fixture)

    write("fixture.cpp", "int main() { return 0; }\n")
    for name, version_parts in {
        "driver-older": (1, 16, 999, 0),
        "driver-minimum": (1, 17, 0, 0),
        "driver-packaged": tuple(map(int, packaged.split("."))),
        "driver-major-two": (2, 0, 0, 0),
        "driver-major-zero": (0, 99, 0, 0),
        "driver-file-absent": None,
        "driver-version-unreadable": None,
    }.items():
        folder = work / name / "System32/drivers"
        folder.mkdir(parents=True)
        driver = folder / "ViGEmBus.sys"
        if version_parts:
            number = ",".join(map(str, version_parts))
            write("fixture.rc", f"1 VERSIONINFO\nFILEVERSION {number}\nPRODUCTVERSION {number}\nBEGIN\nEND\n")
            run(args.windres.resolve(), "-i", "fixture.rc", "-o", "fixture.o")
            run(compiler, "fixture.cpp", "fixture.o", "-o", driver)
        elif name == "driver-version-unreadable":
            driver.write_bytes(b"not a versioned driver")
        case(name, "driver", work / name)
    case("driver-windows-readonly", "driver", "actual")

    write("inputs.jsonl", "".join(json.dumps(row) + "\n" for row in cases))
    tool = args.rust_anything.resolve()
    run(tool, "app", "record", ".", "--no-traps", "--name", "windows-host-admin-readonly",
        "--inputs", "inputs.jsonl", "--", "./original.exe")
    report = work / "replay.json"
    with report.open("w", encoding="utf-8") as output:
        run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=output)
    result = json.loads(report.read_text(encoding="utf-8"))
    assert (result["passed"], result["total"], result["skipped"]) == (len(cases), len(cases), 0), report
    print(f"{len(cases)} matching Locale and ViGEmBus status responses at {report}")


if __name__ == "__main__":
    main()
