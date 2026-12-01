"""Install the same Android shutdown adapter used by the vendored client."""
from pathlib import Path
import shutil


def integrate(native):
    repo = Path(__file__).resolve().parents[4]
    name = "piulink_android_control_stop.inc"
    source = repo / "piulink-android/app/src/main/jni/moonlight-core/moonlight-common-c/src" / name
    if source.resolve() != (native / name).resolve():
        shutil.copy2(source, native / name)
    path = native / "ControlStream.c"
    code = path.read_text()
    start = code.index("int stopControlStream(void) {")
    end = code.index("// Called by the input stream", start)
    path.write_text(code[:start] + f'#include "{name}"\n\n' + code[end:])
