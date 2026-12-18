#!/usr/bin/env python3
"""Build a compact, high-signal Code Knowledge Index for PiuLink Support Bot.

Extracts ONLY diagnostic-relevant anchors from the PiuLink repository:
  1. Diagnostic event codes (events.txt -> exact emit sites across platforms)
  2. Error strings, error codes, and failure messages (Rust / C# / Java / ObjC / ArkTS / Go)
  3. Core module responsibility cards (file path, platform, key symbols & ports/constants)

Output: services/piulink-support/knowledge/code_index.json (~80-250 KB, zero secrets).
"""
from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import re
import subprocess
from collections import defaultdict
from pathlib import Path
from typing import Any

# Target source roots relative to repository root
SCAN_ROOTS = (
    ("apps/windows-client/rust-client/src", "windows-client"),
    ("apps/windows-host/src", "windows-host"),
    ("apps/macos-client", "macos-client"),
    ("apps/linux-client/rust-client/src", "linux-client"),
    ("apps/linux-host/rust-host/src", "linux-host"),
    ("apps/ios-client", "ios-client"),
    ("apps/harmony-client", "harmony-client"),
    ("engines/rust", "rust-engine"),
    ("crates", "rust-core"),
    ("packages", "dotnet-core"),
    ("piulink-android/app/src/main/java", "android"),
    ("services/diagnostics", "diagnostics-server"),
    ("services/rendezvous", "rendezvous-server"),
)

ALLOWED_EXTS = {".rs", ".cs", ".java", ".kt", ".m", ".mm", ".swift", ".ets", ".ts", ".go", ".py"}
SKIP_DIR_NAMES = {
    "target",
    "bin",
    "obj",
    "build",
    "node_modules",
    ".git",
    "tests",
    "test",
    "__pycache__",
    ".venv",
    "vendor",
}

# Patterns for extracting high-signal error messages & codes
ERROR_LINE_RE = re.compile(
    r"(?:bail!|anyhow!|Err\(|return\s+Err|Log\.e\(|logger\.error|throw\s+new\s+\w*Exception|"
    r"error!\(|warn!\(|invalid_payload|0x[0-9a-fA-F]{6,8}|os error \d+)",
    re.IGNORECASE,
)
QUOTED_STR_RE = re.compile(r'"([^"\\]{10,160})"')
HEX_ERR_RE = re.compile(r"\b0x[0-9a-fA-F]{6,8}\b")
OS_ERR_RE = re.compile(r"\bos error \d+\b", re.IGNORECASE)
FUNC_DECL_RE = re.compile(
    r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:fn|func|class|struct|enum|interface)\s+([A-Za-z_][A-Za-z0-9_]{2,48})\b"
)
PORT_RE = re.compile(r"\b(48989|48011|47984|47989|8443|5086)\b")

# Secrets / PII guard: never index anything resembling a real credential or personal URL/IP
SECRET_GUARD_RE = re.compile(
    r"(?:BEGIN\s+PRIVATE\s+KEY|ghp_[A-Za-z0-9]{20,}|sk-[A-Za-z0-9]{20,}|AKIA[0-9A-Z]{16})",
    re.IGNORECASE,
)
NOISY_STR_RE = re.compile(
    r"^(?:https?://|application/|text/|image/|utf-8|SELECT |INSERT |UPDATE |CREATE TABLE|[0-9.\-_/\\: ]+$)",
    re.IGNORECASE,
)

# Domain keyword extractor for compact tags
TAG_TOKEN_RE = re.compile(r"[a-zA-Z][a-zA-Z0-9_.-]{2,32}|[\u4e00-\u9fff]{2,8}")
STOP_WORDS = {
    "the", "and", "for", "with", "from", "this", "that", "into", "when", "not", "are", "was",
    "true", "false", "null", "none", "self", "return", "pub", "async", "await", "const", "let",
    "var", "mut", "impl", "match", "else", "string", "str", "vec", "option", "result", "error",
    "err", "warn", "info", "debug", "format", "println", "new", "get", "set", "src", "main",
}


def detect_git_commit(repo_root: Path) -> str:
    try:
        out = subprocess.check_output(
            ["git", "-C", str(repo_root), "rev-parse", "--short", "HEAD"],
            stderr=subprocess.DEVNULL,
            timeout=5,
        )
        return out.decode("utf-8", errors="ignore").strip()
    except Exception:
        return "unknown"


def load_diagnostic_events(repo_root: Path) -> list[str]:
    events_file = repo_root / "services" / "diagnostics" / "events.txt"
    if not events_file.is_file():
        return []
    codes: list[str] = []
    for line in events_file.read_text(encoding="utf-8", errors="ignore").splitlines():
        code = line.strip()
        if code and not code.startswith("#"):
            codes.append(code)
    return codes


def iter_source_files(repo_root: Path):
    for rel_root, platform in SCAN_ROOTS:
        root_dir = repo_root / rel_root
        if not root_dir.exists():
            continue
        for dirpath, dirnames, filenames in os.walk(root_dir):
            dirnames[:] = sorted(
                d for d in dirnames if d.lower() not in SKIP_DIR_NAMES and not d.startswith(".")
            )
            for fname in sorted(filenames):
                fpath = Path(dirpath) / fname
                if fpath.suffix.lower() not in ALLOWED_EXTS:
                    continue
                if "test" in fname.lower() and fname.lower() != "latest.rs":
                    continue
                try:
                    if fpath.stat().st_size > 400_000:
                        continue
                except OSError:
                    continue
                yield fpath, platform


def extract_tags(text: str, *, limit: int = 14) -> list[str]:
    seen: list[str] = []
    seen_set: set[str] = set()
    for m in TAG_TOKEN_RE.finditer(text):
        tok = m.group(0).lower().strip("._-")
        if len(tok) < 2 or tok in STOP_WORDS or tok in seen_set:
            continue
        seen_set.add(tok)
        seen.append(tok)
        if len(seen) >= limit:
            break
    return seen


def clean_snippet(line: str, max_len: int = 120) -> str:
    s = " ".join(line.strip().split())
    if len(s) > max_len:
        return s[: max_len - 1] + "…"
    return s


def build_index(repo_root: Path, *, max_error_entries: int = 220, max_module_entries: int = 140) -> dict[str, Any]:
    event_codes = load_diagnostic_events(repo_root)
    event_code_set = set(event_codes)
    # Precompile exact quoted event-code matcher
    event_code_re = (
        re.compile(r'"(' + "|".join(re.escape(c) for c in sorted(event_codes, key=len, reverse=True)) + r')"')
        if event_codes
        else None
    )

    event_hits: dict[str, list[dict[str, Any]]] = defaultdict(list)
    error_entries: list[dict[str, Any]] = []
    seen_error_keys: set[str] = set()
    module_entries: list[dict[str, Any]] = []

    file_count = 0
    for fpath, platform in iter_source_files(repo_root):
        try:
            text = fpath.read_text(encoding="utf-8", errors="ignore")
        except OSError:
            continue
        if SECRET_GUARD_RE.search(text):
            continue

        file_count += 1
        rel_path = fpath.relative_to(repo_root).as_posix()
        lines = text.splitlines()

        # 1. Event code emit locations
        if event_code_re is not None:
            for idx, line in enumerate(lines, start=1):
                if '"' not in line:
                    continue
                for m in event_code_re.finditer(line):
                    code = m.group(1)
                    if code in event_code_set and len(event_hits[code]) < 4:
                        event_hits[code].append(
                            {
                                "platform": platform,
                                "loc": f"{rel_path}:{idx}",
                                "ctx": clean_snippet(line, 96),
                            }
                        )

        # 2. High-signal error strings & codes
        per_file_errors = 0
        for idx, line in enumerate(lines, start=1):
            if per_file_errors >= 3 or len(error_entries) >= max_error_entries:
                break
            if not ERROR_LINE_RE.search(line):
                continue
            quotes = [
                q.strip()
                for q in QUOTED_STR_RE.findall(line)
                if not NOISY_STR_RE.match(q.strip()) and not SECRET_GUARD_RE.search(q)
            ]
            hex_codes = HEX_ERR_RE.findall(line)
            os_errs = OS_ERR_RE.findall(line)
            if not quotes and not hex_codes and not os_errs:
                continue

            primary_msg = quotes[0] if quotes else clean_snippet(line, 110)
            # Filter overly generic placeholders
            if len(primary_msg) < 12 or primary_msg.count("{}") > 2:
                continue
            dedup_key = f"{platform}:{primary_msg[:64].lower()}"
            if dedup_key in seen_error_keys:
                continue
            seen_error_keys.add(dedup_key)
            per_file_errors += 1

            codes_found = list(dict.fromkeys([c.lower() for c in hex_codes + os_errs]))
            error_entries.append(
                {
                    "id": f"err:{len(error_entries) + 1}",
                    "kind": "error_anchor",
                    "platform": platform,
                    "loc": f"{rel_path}:{idx}",
                    "title": primary_msg[:110],
                    "codes": codes_found,
                    "summary": f"[{platform}] {rel_path}:{idx} 报错/失败分支：{primary_msg[:120]}",
                    "tags": extract_tags(f"{platform} {rel_path} {primary_msg} {' '.join(codes_found)}"),
                }
            )

        # 3. Module responsibility card (top doc comment + key symbols + ports)
        if len(module_entries) < max_module_entries and len(lines) >= 25:
            doc_lines: list[str] = []
            for raw_l in lines[:18]:
                stripped = raw_l.strip()
                if stripped.startswith(("///", "//!", "//", "/*", "*", "#")) and not stripped.startswith("#!"):
                    cleaned = stripped.lstrip("/*!#/ ").strip()
                    if len(cleaned) >= 6 and not cleaned.lower().startswith(("copyright", "license", "spdx")):
                        doc_lines.append(cleaned)
                        if len(doc_lines) >= 2:
                            break
                elif stripped and not stripped.startswith(("use ", "import ", "package ", "using ", "#include", "from ")):
                    break

            symbols: list[str] = []
            for raw_l in lines[:260]:
                m = FUNC_DECL_RE.match(raw_l)
                if m:
                    sym = m.group(1)
                    if sym not in symbols and not sym.startswith("test_"):
                        symbols.append(sym)
                        if len(symbols) >= 6:
                            break

            ports = sorted(set(PORT_RE.findall(text)))
            if doc_lines or len(symbols) >= 2 or ports:
                doc_summary = " ".join(doc_lines)[:110]
                sym_str = ", ".join(symbols[:5])
                port_str = f"；涉及端口 {', '.join(ports)}" if ports else ""
                summary = f"[{platform}] `{rel_path}`"
                if doc_summary:
                    summary += f"：{doc_summary}"
                if sym_str:
                    summary += f"（关键符号：{sym_str}）"
                summary += port_str

                module_entries.append(
                    {
                        "id": f"mod:{rel_path}",
                        "kind": "module_card",
                        "platform": platform,
                        "loc": rel_path,
                        "title": f"{platform}/{fpath.name}",
                        "codes": ports,
                        "summary": summary[:180],
                        "tags": extract_tags(f"{platform} {rel_path} {doc_summary} {sym_str} {' '.join(ports)}"),
                    }
                )

    # Assemble event_code entries
    event_entries: list[dict[str, Any]] = []
    for code in event_codes:
        hits = event_hits.get(code, [])
        platforms = sorted({h["platform"] for h in hits})
        if hits:
            locs = "; ".join(f"{h['loc']} ({h['ctx'][:60]})" for h in hits[:3])
            summary = f"诊断事件 `{code}` 触发位置：{locs}"
        else:
            summary = f"诊断事件 `{code}`（已登记在服务端 events.txt 白名单）"
        event_entries.append(
            {
                "id": f"evt:{code}",
                "kind": "event_code",
                "platform": platforms[0] if len(platforms) == 1 else "multi",
                "platforms": platforms,
                "loc": hits[0]["loc"] if hits else "services/diagnostics/events.txt",
                "title": code,
                "codes": [code.lower()],
                "summary": summary[:220],
                "tags": extract_tags(f"{code} {' '.join(platforms)} {summary}"),
            }
        )

    entries = event_entries + error_entries + module_entries
    return {
        "schema": 1,
        "git_commit": detect_git_commit(repo_root),
        "generated_at": dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "stats": {
            "scanned_files": file_count,
            "event_codes": len(event_entries),
            "error_anchors": len(error_entries),
            "module_cards": len(module_entries),
            "total_entries": len(entries),
        },
        "entries": entries,
    }


def sync_source_mirror(repo_root: Path, mirror_root: Path) -> int:
    """Copy clean, secret-free source files into knowledge/src for sandboxed line-range reading."""
    import shutil

    if mirror_root.exists():
        shutil.rmtree(mirror_root, ignore_errors=True)
    mirror_root.mkdir(parents=True, exist_ok=True)
    copied = 0
    for fpath, _ in iter_source_files(repo_root):
        try:
            text = fpath.read_text(encoding="utf-8", errors="ignore")
        except OSError:
            continue
        if SECRET_GUARD_RE.search(text):
            continue
        rel = fpath.relative_to(repo_root)
        dest = mirror_root / rel
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_text(text, encoding="utf-8")
        copied += 1
    return copied


def main() -> None:
    parser = argparse.ArgumentParser(description="Build compact PiuLink code knowledge index.")
    parser.add_argument(
        "--repo-root",
        type=Path,
        default=Path(__file__).resolve().parents[3],
        help="Path to PiuLink repository root",
    )
    parser.add_argument(
        "--output",
        type=Path,
        default=Path(__file__).resolve().parents[1] / "knowledge" / "code_index.json",
        help="Output JSON path",
    )
    parser.add_argument(
        "--mirror-dir",
        type=Path,
        default=Path(__file__).resolve().parents[1] / "knowledge" / "src",
        help="Sandboxed read-only source mirror directory",
    )
    parser.add_argument(
        "--no-mirror",
        action="store_true",
        help="Skip syncing read-only source mirror",
    )
    args = parser.parse_args()

    index = build_index(args.repo_root.resolve())
    args.output.parent.mkdir(parents=True, exist_ok=True)
    raw = json.dumps(index, ensure_ascii=False, separators=(",", ":"))
    args.output.write_text(raw, encoding="utf-8")
    size_kb = len(raw.encode("utf-8")) / 1024.0
    print(
        f"Built {args.output} ({size_kb:.1f} KB, commit={index['git_commit']}): "
        f"{index['stats']}"
    )
    if not args.no_mirror:
        copied = sync_source_mirror(args.repo_root.resolve(), args.mirror_dir.resolve())
        print(f"Synced {copied} clean source files to {args.mirror_dir}")


if __name__ == "__main__":
    main()
