#!/usr/bin/env python3
"""Read-only workspace lookup & source reader for PiuLink Support AI (sandboxed).

Supports:
  1. `python3 lookup.py "keywords"` -> searches code_index.json (top 8 with file:line) + *.md docs
  2. `python3 lookup.py --grep "exact_or_regex"` -> searches mirrored clean source files in knowledge/src/
  3. `python3 lookup.py --file <rel_path> --line <N> [--context 30]` -> reads numbered source lines safely
"""
from __future__ import annotations

import argparse
import json
import os
import re
from pathlib import Path

KNOWLEDGE_DIR = Path(__file__).resolve().parent
SRC_DIR = KNOWLEDGE_DIR / "src"
TOKEN_RE = re.compile(r"[a-zA-Z0-9_.-]{2,}|[\u4e00-\u9fff]{2,}")


def tokenize(text: str) -> list[str]:
    tokens: list[str] = []
    for m in TOKEN_RE.finditer(text.lower()):
        tok = m.group(0).strip("._-")
        if len(tok) >= 2:
            tokens.append(tok)
            if re.match(r"^[\u4e00-\u9fff]+$", tok) and len(tok) > 2:
                for i in range(len(tok) - 1):
                    tokens.append(tok[i : i + 2])
    return list(dict.fromkeys(tokens))


def search_code_index(query: str, limit: int = 8) -> list[str]:
    index_file = KNOWLEDGE_DIR / "code_index.json"
    if not index_file.is_file():
        return []
    try:
        entries = json.loads(index_file.read_text(encoding="utf-8")).get("entries") or []
    except Exception:
        return []

    q_lower = query.lower().strip()
    q_tokens = tokenize(query)
    scored: list[tuple[float, str]] = []
    for item in entries:
        if not isinstance(item, dict):
            continue
        title = str(item.get("title") or "")
        loc = str(item.get("loc") or "")
        summary = str(item.get("summary") or "")
        codes = " ".join(str(c) for c in (item.get("codes") or []))
        tags = " ".join(str(t) for t in (item.get("tags") or []))
        hay = f"{title} {loc} {codes} {tags} {summary}".lower()

        score = 0.0
        if q_lower and q_lower in hay:
            score += 12.0
        for tok in q_tokens:
            if tok in hay:
                score += 3.0 if tok in codes.lower() or tok in title.lower() else 1.2
        if score >= 2.2:
            scored.append((score, f"- [{item.get('kind', 'code')}] ({loc}) {summary}"))

    scored.sort(key=lambda x: x[0], reverse=True)
    return [s for _, s in scored[:limit]]


def search_docs(query: str, limit: int = 4) -> list[str]:
    q_tokens = tokenize(query)
    q_lower = query.lower().strip()
    scored: list[tuple[float, str]] = []

    for md_path in sorted(KNOWLEDGE_DIR.glob("*.md")):
        text = md_path.read_text(encoding="utf-8", errors="ignore")
        sections = re.split(r"\n(?=#{1,3}\s)", text)
        for sec in sections:
            sec_clean = sec.strip()
            if len(sec_clean) < 20:
                continue
            low = sec_clean.lower()
            score = 0.0
            if q_lower and q_lower in low:
                score += 10.0
            for tok in q_tokens:
                if tok in low:
                    score += 1.5
            if score >= 3.0:
                snippet = sec_clean[:750] + ("…" if len(sec_clean) > 750 else "")
                scored.append((score, f"[{md_path.name}]\n{snippet}"))

    scored.sort(key=lambda x: x[0], reverse=True)
    return [s for _, s in scored[:limit]]


def grep_source(pattern: str, limit: int = 20) -> list[str]:
    if not SRC_DIR.is_dir():
        return ["(源码镜像目录 knowledge/src 尚未同步)"]
    try:
        rx = re.compile(pattern, re.IGNORECASE)
    except re.error:
        rx = re.compile(re.escape(pattern), re.IGNORECASE)

    # Multi-word fallback: if exact regex matches nothing, match files containing all space-separated terms
    terms = [t.lower() for t in pattern.split() if len(t) >= 2]
    hits: list[str] = []
    fallback_hits: list[str] = []
    for dirpath, dirnames, filenames in os.walk(SRC_DIR):
        dirnames.sort()
        for fname in sorted(filenames):
            fpath = Path(dirpath) / fname
            rel = fpath.relative_to(SRC_DIR).as_posix()
            try:
                text = fpath.read_text(encoding="utf-8", errors="ignore")
            except OSError:
                continue
            lines = text.splitlines()
            for idx, line in enumerate(lines, start=1):
                if rx.search(line):
                    snippet = " ".join(line.strip().split())[:140]
                    hits.append(f"{rel}:{idx}: {snippet}")
                    if len(hits) >= limit:
                        return hits
            if not hits and len(terms) >= 2 and len(fallback_hits) < limit:
                low_text = text.lower()
                if all(t in low_text for t in terms):
                    for idx, line in enumerate(lines, start=1):
                        if terms[0] in line.lower() or terms[-1] in line.lower():
                            snippet = " ".join(line.strip().split())[:140]
                            fallback_hits.append(f"{rel}:{idx}: {snippet}")
                            break
    return hits or fallback_hits


def read_source_lines(rel_path: str, line: int = 1, context: int = 30) -> str:
    if not SRC_DIR.is_dir():
        return "(源码镜像目录 knowledge/src 尚未同步)"
    clean_rel = re.sub(r":\d+(?:-\d+)?$", "", rel_path.strip()).lstrip("/\\")
    target = (SRC_DIR / clean_rel).resolve()
    src_root = SRC_DIR.resolve()
    try:
        target.relative_to(src_root)
    except ValueError:
        return "错误：仅允许读取 knowledge/src/ 内的源码文件。"
    if not target.is_file():
        return f"未找到源码文件：{clean_rel}"

    lines = target.read_text(encoding="utf-8", errors="ignore").splitlines()
    ctx = max(5, min(60, context))
    start = max(1, line - ctx)
    end = min(len(lines), line + ctx)
    out = [f"=== {clean_rel} (L{start}-L{end} / {len(lines)}) ==="]
    for i in range(start, end + 1):
        marker = ">>" if i == line else "  "
        out.append(f"{marker} {i:4d}: {lines[i - 1]}")
    return "\n".join(out)


def main() -> None:
    parser = argparse.ArgumentParser(description="Read-only lookup for PiuLink docs, code index & source.")
    parser.add_argument("query", nargs="*", help="Search keywords, error codes, or event names")
    parser.add_argument("--scope", choices=("all", "code", "docs"), default="all")
    parser.add_argument("--grep", dest="grep_pattern", default="", help="Search exact/regex pattern in mirrored source")
    parser.add_argument("--file", dest="file_path", default="", help="Relative source path inside knowledge/src/")
    parser.add_argument("--line", type=int, default=1, help="Center line number for --file")
    parser.add_argument("--context", type=int, default=30, help="Context lines before/after --line (max 60)")
    args = parser.parse_args()

    if args.file_path:
        print(read_source_lines(args.file_path, line=args.line, context=args.context))
        return

    if args.grep_pattern:
        hits = grep_source(args.grep_pattern)
        if not hits:
            print(f"源码中未匹配到：{args.grep_pattern}")
        else:
            print("=== 源码全文命中 ===")
            print("\n".join(hits))
        return

    query = " ".join(args.query).strip()
    if not query:
        parser.print_help()
        return

    out: list[str] = []
    if args.scope in ("all", "code"):
        hits = search_code_index(query)
        if hits:
            out.append("=== 代码索引命中（可用 --file <路径> --line <行号> 精读源码）===")
            out.extend(hits)
    if args.scope in ("all", "docs"):
        hits = search_docs(query)
        if hits:
            out.append("=== 用户文档命中 ===")
            out.extend(hits)

    if not out:
        print("未命中相关记录，请换用更具体的关键词，或用 --grep 搜索源码原文。")
    else:
        print("\n".join(out))


if __name__ == "__main__":
    main()
