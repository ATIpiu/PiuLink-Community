"""Replay pinned Moonlight input events against the generated Windows Rust bindings."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
for field in ("source", "cxx", "rustc", "rust-anything", "output"):
    parser.add_argument("--" + field, type=Path, required=True)
args = parser.parse_args()
audit = Path(__file__).resolve().parent
manifest = json.loads((audit.parents[1] / "upstream.json").read_text())
wire = audit.parents[4] / "engines/rust/integration/wire"
sys.path.insert(0, str(wire))

from input_adapter import client_inputs, client_keyboard
from pointer_adapter import client as client_pointer

source = args.source.resolve()
common = source / "moonlight-common-c/moonlight-common-c"
for repo, key in ((source, "upstreamCommit"), (common, "moonlightCommonCommit")):
    actual = subprocess.check_output(["git", "-C", repo, "rev-parse", "HEAD"], text=True).strip()
    if actual != manifest[key]:
        raise ValueError(f"Expected {manifest[key]}, found {actual} in {repo}")


def original(name):
    return subprocess.check_output(["git", "-C", common, "show", f"HEAD:src/{name}"], text=True)


def section(text, start, finish, after=""):
    begin = text.index(start, text.index(after))
    return text[begin:text.index(finish, begin)]


def sources(directory, text, binding):
    directory.mkdir()
    parts = {
        "keyboard": section(text, "    typedef char PlKeyboard" if binding else "    // For proper behavior",
                            "    err = LbqOfferQueueItem", "int LiSendKeyboardEvent2"),
        "relative": section(text, "                bool more =", "                // Don't hold"),
        "absolute": section(text, "            pl_pointer_absolute" if binding else "            holder->packet.mouseMoveAbs.x",
                            "            // The state change"),
        "button": section(text, "    pl_pointer_button" if binding else "    holder->packet.mouseButton.header.size",
                          "    err = LbqOfferQueueItem"),
        "vertical": section(text, "\n        pl_pointer_scroll" if binding else "\n        holder->packet.scroll.header.size",
                            "        err = LbqOfferQueueItem"),
        "horizontal": section(text, "    pl_pointer_hscroll" if binding else "    holder->packet.hscroll.header.size",
                              "    err = LbqOfferQueueItem"),
        "controller": section(text, "static int sendControllerEventInternal(", "    err = LbqOfferQueueItem")
                      + "    return 0;\n}\n",
        "merge": section(text, "                NV_MULTI_CONTROLLER_PACKET merged" if binding
                         else "                if (newPkt->buttonFlags", "                // Remove the batchable controller")
                 + section(text, "                *origPkt = merged;" if binding else "                origPkt->leftTrigger =",
                           "                // Free the batched"),
    }
    for name, value in parts.items():
        (directory / f"{name}.inc").write_text(value)


args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="client-input-wire-", dir=args.output)).resolve()
native = original("InputStream.c")
(work / "Input.h").write_text(original("Input.h"))
(work / "piulink_fec.h").write_bytes((wire / "fec.h").read_bytes())
constants = original("Limelight.h") + original("Limelight-internal.h") + native
(work / "constants.inc").write_text("\n".join(re.findall(
    r"^#define (?:MODIFIER_\w+|MISC_FLAG|SPECIAL_FLAG|MAX_GAMEPADS|CTRL_CHANNEL_GAMEPAD_BASE) +[^\n]+",
    constants, re.M)))
sources(work / "native", native, False)
sources(work / "ported", client_inputs(client_pointer(client_keyboard(native))), True)
symbols = ("pl_write_key", "pl_pointer_relative", "pl_pointer_absolute", "pl_pointer_button",
           "pl_pointer_scroll", "pl_pointer_hscroll", "pl_pad_write", "pl_batch_input")
(work / "bindings.inc").write_text("""
template<typename Function>
Function binding(const char* name) {
    static HMODULE library = LoadLibraryW(L"input_rust.dll");
    FARPROC address = library ? GetProcAddress(library, name) : nullptr;
    if (!address) std::abort();
    return reinterpret_cast<Function>(address);
}
""" + "\n".join(f'#define {name} binding<decltype(&{name})>("{name}")' for name in symbols))
(work / "input.rs").write_text("\n".join(
    f'#[path = "{(wire / (name + ".rs")).as_posix()}"] mod {name};'
    for name in ("keyboard", "pointer", "gamepad", "input_batch")))

env = dict(os.environ, PATH=str(args.cxx.resolve().parent) + os.pathsep + os.environ["PATH"])


def run(*command, **kwargs):
    return subprocess.run(command, cwd=work, env=env, check=True, **kwargs)


for folder, executable, flags in (("native", "original.exe", []), ("ported", "candidate.exe", ["-DRUST_INPUT"])):
    run(args.cxx.resolve(), "-std=c++20", "-O2", "-static", "-I", work, "-I", work / folder,
        *flags, audit / "input.cpp", "-o", executable)
run(args.rustc.resolve(), "--edition=2021", "--crate-type=cdylib", "-O", "input.rs", "-o", "input_rust.dll")

cases = []


def add(operation, version, sunshine, *arguments):
    cases.append({"name": f"{operation}-{len(cases)}", "args": [operation, *map(str, (version, sunshine, *arguments))]})


for version, sunshine in ((3, 0), (4, 0), (7, 0), (7, 1)):
    for x, y in ((0, 0), (1, -1), (-32768, 32767), (-32769, 32768), (170029, -65001)):
        add("relative", version, sunshine, x, y)
    for x, y, w, h in ((0, 0, 1, 1), (3839, 2159, 3840, 2160), (-7, 999, 32767, 32767)):
        add("absolute", version, sunshine, x, y, w, h)
    for action in (7, 8):
        for button in (1, 3, 5):
            add("button", version, sunshine, action, button)
    for amount in (-32768, -120, -1, 1, 120, 32767):
        add("vertical", version, sunshine, amount)
        if sunshine:
            add("horizontal", version, sunshine, amount)
    for slot, mask, buttons in ((0, 1, 0), (1, 3, 0x200000), (15, 0xffff, -32768), (19, 0x9001, 0x108040)):
        add("pad", version, sunshine, slot, mask, buttons)
    if version != 3:
        for slot, mask, buttons in ((1, 3, 0x0100), (2, 3, 0x0100), (1, 1, 0x0100), (1, 3, 0x0200), (1, 3, 0x10100)):
            add("merge", version, sunshine, 1, 3, 0x0100, slot, mask, buttons)
for sunshine in (0, 1):
    for key in (0x41, 0x805b, 0x805c, *range(0x80a0, 0x80a6)):
        for action, modifiers in ((3, 0), (4, 0xf)):
            add("key", 7, sunshine, key, action, modifiers, 1)

(work / "inputs.jsonl").write_text("".join(json.dumps(case) + "\n" for case in cases))
tool = args.rust_anything.resolve()
run(tool, "app", "record", ".", "--no-traps", "--name", "windows-client-input-wire",
    "--inputs", "inputs.jsonl", "--", "./original.exe")
with (work / "replay.json").open("w", encoding="utf-8") as report:
    run(tool, "app", "replay", ".", "--build", "./candidate.exe", "--json", stdout=report)
result = json.loads((work / "replay.json").read_text())
if result["passed"] != len(cases) or result["total"] != len(cases) or result["skipped"]:
    raise RuntimeError(f"Incomplete input replay: {work / 'replay.json'}")
print(f"{len(cases)} matching Windows input traces; {work / 'replay.json'}")
