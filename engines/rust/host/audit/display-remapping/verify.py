"""Record and replay the pinned Sunshine display remapping rules."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

parser = argparse.ArgumentParser()
for arg in ("source", "cxx", "candidate", "rust-anything", "output"):
    parser.add_argument(f"--{arg}", type=Path, required=True)
args = parser.parse_args()
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="display-remapping-", dir=args.output)).resolve()
here = Path(__file__).resolve().parent
env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])
revision = "14ffa6fdaa53f7b51512be2b3d24f3939695403c"
sources = {
    path: subprocess.check_output(["git", "-C", str(args.source), "show", f"{revision}:{path}"], encoding="utf-8")
    for path in ("src/config.h", "src/config.cpp", "src/display_device.cpp")
}


def extract(source, start, end, filename):
    text = sources[source]
    first = text.index(start)
    last = text.index(end, first)
    (work / filename).write_text(text[first:last], encoding="utf-8")


extract("src/config.h", "enum class config_option_e", "config_option_e configuration_option;", "config_types.inc")
extract("src/config.cpp", "video_t::dd_t::config_option_e config_option_from_view", "  }  // namespace dd", "config_parser.inc")
extract("src/display_device.cpp", "unsigned int stou(", "     * @brief Parse device preparation", "mode_parsers.tmp")
# Drop the start of the documentation comment for the next function.
part = (work / "mode_parsers.tmp").read_text(encoding="utf-8")
(work / "mode_parsers.inc").write_text(re.sub(r"/\*\*\s*$", "", part), encoding="utf-8")
extract("src/display_device.cpp", "std::optional<SingleDisplayConfiguration::DevicePreparation> parse_device_prep_option(", "     * @brief Indicates which remapping", "mode_options.tmp")
part = (work / "mode_options.tmp").read_text(encoding="utf-8")
(work / "mode_options.inc").write_text(re.sub(r"/\*\*\s*$", "", part), encoding="utf-8")
extract("src/display_device.cpp", "enum class remapping_type_e", "     * @brief Construct a settings manager", "remapping.tmp")
part = (work / "remapping.tmp").read_text(encoding="utf-8")
(work / "remapping.inc").write_text(re.sub(r"/\*\*\s*$", "", part), encoding="utf-8")
extract("src/display_device.cpp", "std::variant<failed_to_parse_tag_t, configuration_disabled_tag_t, SingleDisplayConfiguration> parse_configuration(", "}  // namespace display_device", "parse_configuration.inc")


def run(*command, **kwargs):
    return subprocess.run(command, cwd=work, env=env, check=True, **kwargs)


run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", work, here / "original.cpp", "-o", "original.exe")
shutil.copy2(args.candidate.resolve(), work / "candidate.exe")
cases = []


def case(name, *, groups=None, flags=(1, 1, 1), mode=(1920, 1080, 60),
         prep="verify_only", hdr="auto", request_hdr=1, manual=("2560x1440", "59.9400")):
    tree = dict(mixed=[], resolution_only=[], refresh_rate_only=[])
    tree.update(groups or {})
    modes = {0: "disabled", 1: "auto", 2: "manual", 3: "unrecognized"}
    res, fps, sops = flags
    args = [prep, modes[res], modes[fps], hdr, *map(str, (sops, request_hdr, *mode)),
            *manual, json.dumps(tree)]
    cases.append({"name": name, "args": args})


mixed = [
    dict(requested_resolution="1920x1080", requested_fps="60", final_resolution="1600x900", final_refresh_rate="59.9400"),
    dict(requested_fps=60, final_refresh_rate="120"),
    dict(final_refresh_rate="50"),
]
all_groups = dict(mixed=mixed,
                  resolution_only=[dict(final_resolution="1280x720", requested_fps="invalid")],
                  refresh_rate_only=[dict(final_refresh_rate="90", final_resolution="invalid")])
for res in (0, 1):
    for fps in (0, 1):
        for sops in (0, 1):
            for dimensions in ((1920, 1080, 60), (1280, 720, 30), (1920, 1080, 30)):
                flags = (res, fps, sops)
                case("groups-" + "-".join(map(str, flags + dimensions)), groups=all_groups, flags=flags, mode=dimensions)
case("empty")
case("first-match", groups=dict(mixed=[dict(final_refresh_rate="30"), dict(final_refresh_rate="90")]))
case("unmatched", groups=dict(mixed=[dict(requested_fps="61", final_refresh_rate="90")]))
case("space-and-zeroes", groups=dict(mixed=[dict(requested_resolution=" 01920x01080 ",
      requested_fps=" 060 ", final_resolution=" 1280x720 ", final_refresh_rate="00059.99500")]))
case("decimal-trailing-point", groups=dict(mixed=[dict(final_refresh_rate="60.")]))
case("fractional-request", groups=dict(mixed=[dict(requested_fps="60.0", final_refresh_rate="90")]))
case("leading-plus", groups=dict(mixed=[dict(final_refresh_rate="+60")]))
case("too-large-size", groups=dict(mixed=[dict(final_resolution="4294967296x1080")]))
case("too-large-rate", groups=dict(mixed=[dict(final_refresh_rate="4294967296")]))
case("empty-final-values", groups=dict(mixed=[dict(final_resolution=" ", final_refresh_rate="")]))
case("invalid-before-match", groups=dict(mixed=[dict(final_resolution="bad"), dict(final_refresh_rate="120")]))
case("invalid-after-match", groups=dict(mixed=[dict(final_refresh_rate="120"), dict(final_resolution="bad")]))
case("numeric-final", groups=dict(mixed=[dict(final_refresh_rate=72)]))
case("sops-off-invalid-row", flags=(1, 1, 0), groups=dict(mixed=[dict(final_resolution="bad")]))
case("sops-off-requested-resolution", flags=(1, 1, 0), groups=dict(mixed=[
      dict(requested_resolution="1920x1080", final_refresh_rate="90"), dict(final_refresh_rate="120")]))
case("sops-off-final-resolution", flags=(1, 1, 0), groups=dict(mixed=[
      dict(final_resolution="1280x720", final_refresh_rate="90"), dict(final_refresh_rate="120")]))
case("zero-decimal", groups=dict(mixed=[dict(final_refresh_rate="0.00000")]))
for prep in ("disabled", "verify_only", "ensure_active", "ensure_primary", "ensure_only_display", "unknown"):
    for sops in (0, 1):
        for res, fps in ((2, 2), (2, 1), (1, 2), (2, 0), (0, 2), (3, 3)):
            flags = (res, fps, sops)
            case(f"manual-{prep}-{flags}", prep=prep, flags=flags, groups=all_groups)
for label, value in (("empty", " "), ("zero", "0x0"), ("too-large", "4294967296x720"),
                     ("max", "4294967295x1"), ("upper-x", "1280X720"), ("spaced", " 001280x0720 ")):
    for sops in (0, 1):
        case(f"manual-resolution-{label}-{sops}", flags=(2, 1, sops), manual=(value, "60"))
for label, value in (("empty", ""), ("zero", "0.000000000000"), ("too-large", "4294967296"),
                     ("max", "4294967295"), ("leading-dot", ".06"), ("trailing-dot", "59.")):
    case(f"manual-refresh-{label}", flags=(1, 2, 0), manual=("2560x1440", value))
for mode in ((-1, 1080, 60), (1920, -1, 60), (1920, 1080, -60), (0, 0, 0)):
    for sops in (0, 1):
        case(f"launch-dimensions-{mode}-{sops}", flags=(1, 1, sops), mode=mode)
case("hdr-off-automatic", request_hdr=0)
case("hdr-ignored-explicit-off", hdr="disabled")
case("hdr-ignored-unrecognized", hdr="invalid")
(work / "inputs.jsonl").write_text("".join(json.dumps(case) + "\n" for case in cases), encoding="utf-8")
run(args.rust_anything.resolve(), "app", "record", ".", "--no-traps", "--name", "display-remapping",
    "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as target:
    run(args.rust_anything.resolve(), "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=target)
receipt = json.loads((work / "replay.json").read_text(encoding="utf-8"))
assert receipt["passed"] == receipt["total"] == len(cases) and not receipt["skipped"], receipt
print(f"{len(cases)} display remapping cases matched, {work / 'replay.json'}")
