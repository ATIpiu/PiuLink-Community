"""Compare each SDP mapping, including the documented corrections to normal quality."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

p = argparse.ArgumentParser()
for name in ("source", "cxx", "rustc", "rust-anything", "output"):
    p.add_argument("--" + name, type=Path, required=True)
args = p.parse_args()
audit = Path(__file__).resolve().parent
src = args.source / "src"
args.output.mkdir(parents=True, exist_ok=True)
work = Path(tempfile.mkdtemp(prefix="surround-", dir=args.output)).resolve()
def extract(file, start, end):
    text = (src/file).read_text(encoding="utf8")
    pos = text.index(start)
    return text[pos:text.index(end, pos)]
for name, snippet in {
    "speakers": extract("platform/common.h", "namespace speaker {", "// namespace speaker"),
    "formats": extract("audio.h", "enum stream_config_e", "struct stream_params_t"),
    "configs": extract("audio.cpp", "constexpr auto SAMPLE_RATE", "void encodeThread"),
    "describe": extract("rtsp.cpp", "if (!session.surround_params.empty())", "respond(sock, session"),
}.items():
    (work/(name+".inc")).write_text(snippet)
def run(*cmd, **kwargs):
    env = dict(os.environ, PATH=str(args.cxx.resolve().parent)+os.pathsep+os.environ["PATH"])
    return subprocess.run(cmd,cwd=work,env=env,check=True,**kwargs)
run(args.cxx.resolve(),"-std=c++20","-O2","-static","-iquote",work,audit/"original.cpp","-o","original.exe")
run(args.rustc.resolve(),"--edition=2021","-O",audit/"candidate.rs","-o","candidate.exe")
cases = [{"name":f"standard-{i}","args":["",str(i)]} for i in range(6)]
for mapping in ("642543210","85376543210"):
    for i in range(2):
        cases.append({"name":f"{mapping}-{i}","args":[mapping,str(i)]})
(work/"inputs.jsonl").write_text("".join(json.dumps(row)+"\n" for row in cases))
tool = args.rust_anything.resolve()
run(tool,"app","record",".","--no-traps","--name","surround","--inputs","inputs.jsonl","--","./original.exe")
with (work/"replay.json").open("w") as f:
    subprocess.run([tool,"app","replay",".","--build","./candidate.exe","--json"],cwd=work,stdout=f)
report = json.loads((work/"replay.json").read_text())
assert (report["passed"], report["total"], report["skipped"]) == (7,10,0)
changes = {}
for row in cases:
    observed = [run(work/exe,*row["args"],capture_output=True,text=True).stdout.strip().split("=")[-1]
                for exe in ("original.exe","candidate.exe")]
    if observed[0] != observed[1]:
        changes[row["name"]] = observed
assert changes == {
    "standard-4":["85301245367","85301245673"],
    "642543210-0":["642543210","642543102"],
    "85376543210-0":["85376543210","85376532104"],
}, changes
(work/"intentional-differences.json").write_text(json.dumps(changes,indent=2))
print("Seven identical advertisements; three corrected normal-quality channel maps.",work)
