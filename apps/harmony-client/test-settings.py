"""Check HarmonyOS settings patches/structure (offline) or live emulator Settings UI."""
import argparse
import json
import re
import subprocess
import tempfile
import time
from pathlib import Path

CATEGORIES = ["画面与编码", "触控与键盘", "声音与手柄", "外观与体验", "工具与帮助"]
GROUPS = [
    "视频", "后处理",
    "鼠标和触控", "屏幕控制器",
    "音频", "手柄", "振动", "USB 驱动",
    "界面", "主机", "性能与调试",
    "备份与恢复", "关于",
]
TOGGLES = {
    "视频": ["启用远程串流设置", "开流前自动选码率", "串流中自动调节码率", "丢包保画质", "色彩范围"],
    "音频": ["两端同时播放声音", "空间音频", "音频兼容模式"],
    "振动": ["振动反馈", "音频振动"],
    "手柄": ["多手柄输入", "交换手柄键位（A/B · X/Y）", "手柄运动传感器", "设备运动传感器回退", "手柄触摸板作鼠标"],
    "屏幕控制器": ["显示屏幕控制器", "显示屏幕键盘"],
    "鼠标和触控": ["显示本地光标", "触屏作为触控板", "三指唤出输入法", "低延迟触摸参数", "双击拖动"],
    "主机": ["NVIDIA 游戏优化", "断开后锁定屏幕", "剪贴板隐私保护", "默认与发现端口（高级）"],
    "性能与调试": ["同步解码 / 极低延迟 (实验性)", "VRR 可变刷新率 (实验性)"],
    "界面": ["小图标模式"],
}

HUNK_RE = re.compile(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@")


def validate_unified_diff(patch_path: Path) -> int:
    """Validate that every hunk header in a .patch file matches its actual line counts."""
    lines = patch_path.read_text(encoding="utf-8").splitlines()
    hunk_count = 0
    i = 0
    while i < len(lines):
        m = HUNK_RE.match(lines[i])
        if not m:
            i += 1
            continue
        hunk_count += 1
        expected_old = int(m.group(2)) if m.group(2) is not None else 1
        expected_new = int(m.group(4)) if m.group(4) is not None else 1
        actual_old = 0
        actual_new = 0
        i += 1
        while i < len(lines):
            line = lines[i]
            if line.startswith(("diff --git ", "--- ", "+++ ")) or HUNK_RE.match(line):
                break
            if line.startswith("\\ No newline at end of file"):
                i += 1
                continue
            if line.startswith("-"):
                actual_old += 1
            elif line.startswith("+"):
                actual_new += 1
            elif line.startswith(" ") or line == "":
                actual_old += 1
                actual_new += 1
            else:
                raise AssertionError(f"{patch_path.name}:{i + 1}: unexpected hunk line {line!r}")
            i += 1
            if actual_old >= expected_old and actual_new >= expected_new:
                if i < len(lines) and lines[i].startswith("\\ No newline at end of file"):
                    i += 1
                break
        if actual_old != expected_old or actual_new != expected_new:
            raise AssertionError(
                f"{patch_path.name}: hunk #{hunk_count} count mismatch "
                f"(expected -{expected_old},+{expected_new}, got -{actual_old},+{actual_new})"
            )
    if hunk_count == 0:
        raise AssertionError(f"{patch_path.name}: no unified diff hunks found")
    return hunk_count


def run_static_checks(port_dir: Path) -> None:
    patch_files = sorted(port_dir.glob("*.patch"))
    if not patch_files:
        raise AssertionError(f"No .patch files found in {port_dir}")

    total_hunks = 0
    for patch_file in patch_files:
        total_hunks += validate_unified_diff(patch_file)

    prepare_sh = (port_dir / "prepare.sh").read_text(encoding="utf-8")
    referenced = re.findall(r'"\$port/([^"]+\.patch)"', prepare_sh)
    for rel in referenced:
        if not (port_dir / rel).is_file():
            raise AssertionError(f"prepare.sh references missing patch: {rel}")
    if "settings-unification.patch" not in referenced:
        raise AssertionError("prepare.sh must apply settings-unification.patch")
    if referenced.index("settings-unification.patch") <= referenced.index("host-devices.patch"):
        raise AssertionError("settings-unification.patch must be applied after host-devices.patch")

    unification = (port_dir / "settings-unification.patch").read_text(encoding="utf-8")
    last_pos = -1
    for category in CATEGORIES:
        marker = f"this.SettingsCategoryHeader('{category}')"
        pos = unification.find(marker)
        if pos < 0:
            raise AssertionError(f"Missing unified category header in settings-unification.patch: {category}")
        if pos <= last_pos:
            raise AssertionError(f"Category header out of order: {category}")
        last_pos = pos
        if f"category: '{category}'" not in unification:
            raise AssertionError(f"Missing sidebar category metadata for: {category}")

    required_tokens = [
        "HOLD_QUALITY_ON_LOSS",
        "settings_hold_quality_on_loss",
        "丢包保画质",
        "CLIPBOARD_PRIVACY_FILTER",
        "settings_clipboard_privacy_filter",
        "剪贴板隐私保护",
        "isSensitiveClipboardText",
        "title: '色彩范围'",
        "title: '交换手柄键位（A/B · X/Y）'",
        "默认连接与发现端口 ${DEFAULT_HTTP_PORT}",
    ]
    for token in required_tokens:
        if token not in unification:
            raise AssertionError(f"Missing expected token in settings-unification.patch: {token}")

    if "47989" in unification:
        raise AssertionError("settings-unification.patch should not hardcode legacy port 47989")

    custom_port_patch = (port_dir / "custom-port-and-home.patch").read_text(encoding="utf-8")
    for token in ("DEFAULT_HTTP_PORT = 48989", "DEFAULT_HTTPS_PORT = 48984"):
        if token not in custom_port_patch:
            raise AssertionError(f"Missing port constant in custom-port-and-home.patch: {token}")

    print(
        f"HarmonyOS settings static checks passed: {len(patch_files)} patches "
        f"({total_hunks} hunks), {len(CATEGORIES)} unified categories, {len(GROUPS)} sections."
    )


def run_emulator_checks(hdc_path: Path, target: str, output_path: Path) -> None:
    results = {}

    def hdc(*command):
        result = subprocess.run(
            [str(hdc_path), "-t", target, *command],
            check=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
        )
        if b"[Fail]" in result.stdout or b"ErrorCode:" in result.stdout:
            raise RuntimeError(result.stdout.decode(errors="replace"))

    def flatten(node):
        yield node["attributes"]
        for child in node.get("children", []):
            yield from flatten(child)

    def layout():
        with tempfile.TemporaryDirectory() as scratch:
            dest = Path(scratch) / "layout.json"
            hdc("shell", "uitest", "dumpLayout", "-p", "/data/local/tmp/piulink-settings.json")
            hdc("file", "recv", "/data/local/tmp/piulink-settings.json", str(dest))
            return list(flatten(json.loads(dest.read_text(encoding="utf-8"))))

    def center(node):
        left, top, right, bottom = map(int, re.findall(r"-?\d+", node["bounds"]))
        return (left + right) // 2, (top + bottom) // 2

    def tap(node):
        x, y = center(node)
        hdc("shell", "uitest", "uiInput", "click", str(x), str(y))
        time.sleep(0.55)

    def section(nodes, name):
        return next(
            (n for n in nodes if n["text"] == name and n["type"] == "Text" and n["bounds"].startswith("[210,")),
            None,
        )

    def find_header(name):
        for _ in range(8):
            nodes = layout()
            header = section(nodes, name)
            if header:
                return header
            hdc("shell", "uitest", "uiInput", "swipe", "600", "600", "600", "2220", "1000")
        raise RuntimeError("Missing section " + name)

    def matching_toggle(nodes, label):
        title = next(n for n in nodes if n["text"] == label)
        y = center(title)[1]
        return next(
            n for n in nodes if n["type"] == "Toggle" and n["enabled"] == "true" and abs(center(n)[1] - y) < 80
        )

    initial = layout()
    if not any(n["text"] == "自定义串流体验" for n in initial):
        raise SystemExit("Open PiuLink Settings on the Pura 90 Pro portrait emulator first.")
    if not all(section(initial, name) for name in GROUPS):
        raise SystemExit("Collapse all settings sections before this fixed-profile test.")

    ignored_texts = set(GROUPS + CATEGORIES + ["设置", "自定义串流体验"])
    for name in GROUPS:
        tap(find_header(name))
        nodes = layout()
        samples = [
            n["text"]
            for n in nodes
            if n["text"] and n["type"] == "Text" and n["text"] not in ignored_texts and center(n)[1] > 300
        ]
        if not samples:
            # A group at the bottom expands below the visible screen.
            hdc("shell", "uitest", "uiInput", "swipe", "610", "2340", "610", "830", "1000")
            nodes = layout()
            samples = [
                n["text"]
                for n in nodes
                if n["type"] == "Text" and n["text"] and n["text"] not in ignored_texts and center(n)[1] > 300
            ]
        if not samples:
            raise RuntimeError("No visible controls in " + name)
        results[name] = {"visibleItems": samples}
        for label in TOGGLES.get(name, []):
            try:
                toggle = matching_toggle(layout(), label)
            except StopIteration:
                results[name].setdefault("unavailableInViewport", []).append(label)
                continue
            original = toggle["checked"]
            tap(toggle)
            changed = matching_toggle(layout(), label)
            if changed["checked"] == original:
                results[name].setdefault("unchanged", []).append(label)
                continue
            tap(changed)
            if matching_toggle(layout(), label)["checked"] != original:
                raise RuntimeError("Toggle did not restore: " + label)
            results[name].setdefault("toggleRoundTrips", []).append(label)
        output_path.write_text(json.dumps(results, indent=2, ensure_ascii=False), encoding="utf-8")
        tap(find_header(name))
        print(name, flush=True)

    if any(row.get("unchanged") for row in results.values()) or \
            "两端同时播放声音" not in results["音频"].get("toggleRoundTrips", []):
        raise SystemExit("Settings coverage or toggle round-trip failed; see the output JSON")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--hdc", type=Path)
    parser.add_argument("--target")
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()

    port_dir = Path(__file__).resolve().parent
    run_static_checks(port_dir)

    if args.hdc or args.target or args.output:
        if not (args.hdc and args.target and args.output):
            parser.error("--hdc, --target, and --output must all be provided together for emulator testing.")
        run_emulator_checks(args.hdc, args.target, args.output)


if __name__ == "__main__":
    main()
