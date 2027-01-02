#!/usr/bin/python3
"""Read PiuLink diagnostic reports locally over the operator's SSH session."""
import argparse
from datetime import datetime, timezone
import json
from pathlib import Path
import re

LEVELS = ("debug", "info", "warning", "error")


def level(row):
    if row.get("level") in LEVELS:
        return row["level"]
    code = row["code"]
    if code in ("legacy.warning", "stream.android.video_stalled") or code.endswith(("cleanup_failed", "notification_failed")):
        return "warning"
    if (code == "host.crash" or code.startswith(("connect.", "crash.", "exit.")) or code.endswith((".error", "_failed", ".failed", "_unhandled"))
            or code in ("legacy.severe", "legacy.error", "transfer.host.failed", "pair.rejected",
                        "host.service_stopped", "host.port_blocked", "host.credential_missing", "host.gpu_error")):
        return "error"
    return "debug" if code == "legacy.debug" else "info"


def selected(row):
    if args.level:
        return level(row) == args.level
    return not args.min_level or LEVELS.index(level(row)) >= LEVELS.index(args.min_level)


def summary(row):
    parts = [level(row), row["code"]]
    for key in ("reason", "status", "port", "elapsedMs", "symbol", "value"):
        if key in row:
            parts.append(f"{key}={row[key]}")
    if row.get("detail"):
        parts.append(f"detail={row['detail'][:120]}")
    return " ".join(parts)


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("id", nargs="?", help="read the report with this 20-character receipt")
parser.add_argument("--platform", choices="android ios web windows-host windows-client linux-host linux-client macos-client macos-host harmony-client piulink-support".split())
parser.add_argument("--crashes", action="store_true", help="only list reports with a crash or abnormal exit")
parser.add_argument("--connections", action="store_true", help="only list reports containing connection failures")
parser.add_argument("--usage", action="store_true", help="show locally metered diagnostic intake")
severity = parser.add_mutually_exclusive_group()
severity.add_argument("--level", choices=LEVELS, help="exact event severity")
severity.add_argument("--min-level", choices=LEVELS, help="minimum event severity in list or receipt view")
parser.add_argument("--directory", type=Path, default=Path("/var/lib/piulink-diagnostics"), help="report directory, e.g. for an offline export")
args = parser.parse_args()
directory = args.directory
if args.usage:
    file = directory / ".upload-budget"
    usage = json.loads(file.read_bytes()) if file.exists() else {}
    now = datetime.now(timezone.utc)
    today = usage.get("Today", 0) if usage.get("Day") == now.strftime("%Y-%m-%d") else 0
    month = usage.get("ThisMonth", 0) if usage.get("Month") == now.strftime("%Y-%m") else 0
    print(f"UTC day: {today} bytes charged. UTC month: {month} bytes charged.")
elif args.id:
    if not re.fullmatch("[0-9a-f]{20}", args.id):
        parser.error("invalid receipt")
    file = directory / (args.id + ".json")
    if not file.is_file():
        parser.exit(1, "Report not found or expired.\n")
    data = json.loads(file.read_bytes())
    if args.min_level or args.level:
        data["events"] = [row if "level" in row else dict(row, level=level(row), levelSource="event-code")
                          for row in data["events"] if selected(row)]
    print(json.dumps(data, ensure_ascii=False, indent=2))
else:
    shown = 0
    files = []
    for file in directory.glob("*.json"):
        if not re.fullmatch(r"[0-9a-f]{20}\.json", file.name):
            continue
        try:
            files.append((file.stat().st_mtime, file))
        except FileNotFoundError:
            continue
    for _, file in sorted(files, key=lambda item: item[0], reverse=True):
        try:
            data = json.loads(file.read_bytes())
            crash = any(row["code"] == "host.crash" or row["code"].startswith(("crash.", "exit.")) for row in data["events"])
            connection = any(row["code"].startswith(("connect.", "p2p.", "pair.")) for row in data["events"])
            if (args.platform and args.platform != data["platform"] or args.crashes and not crash
                    or args.connections and not connection):
                continue
            matches = [row for row in data["events"] if selected(row)]
            if not matches:
                continue
            worst = max(matches, key=lambda row: (LEVELS.index(level(row)), row["time"]))
            stamp = datetime.fromtimestamp(file.stat().st_mtime, timezone.utc).strftime("%Y-%m-%d %H:%M UTC")
            print(stamp, file.stem, data["platform"], data["version"], ",".join(name for name, present in (("crash/exit", crash), ("connection", connection), ("description", bool(data.get("description")))) if present) or "events", "|", summary(worst))
            shown += 1
            if shown == 20:
                break
        except FileNotFoundError:
            continue
