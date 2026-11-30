#!/usr/bin/env python3
"""Stage and verify official PiuLink update files before publishing a catalog."""
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import tempfile
import time
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener

ROOT = Path("/srv/piulink-downloads")
RAW = "https://raw.githubusercontent.com/ATIpiu/PiuLink-Community/main/updates/"
RELEASES = "https://github.com/ATIpiu/PiuLink-Community/releases/download/"
SAFE = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,150}")
HASH = re.compile(r"[a-f0-9]{64}")
VERSION = re.compile(r"(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)")
RETAIN = 21 * 86400
MAX_ASSET = 1 << 30
MIN_FREE = 2 << 30


class GitHubRedirects(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        target = urlsplit(newurl)
        if target.scheme != "https" or not target.hostname or not (
            target.hostname == "github.com" or target.hostname.endswith(".githubusercontent.com")
        ):
            raise ValueError("unexpected update redirect")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


http = build_opener(GitHubRedirects())


def get(url):
    request = Request(url, headers={"Accept-Encoding": "identity", "User-Agent": "PiuLink-Update-Mirror/1"})
    return http.open(request, timeout=30)


def require_text(record, field, pattern):
    value = record.get(field)
    if not isinstance(value, str) or not pattern.fullmatch(value):
        raise ValueError(f"invalid catalog {field}")
    return value


def files_for(catalog):
    if not isinstance(catalog, dict) or not catalog or len(catalog) > 64:
        raise ValueError("invalid update channel catalog")
    files = {}
    for channel, record in catalog.items():
        if not SAFE.fullmatch(channel) or not isinstance(record, dict):
            raise ValueError("invalid update channel")
        require_text(record, "version", VERSION)
        tag = require_text(record, "tag", SAFE)
        name = require_text(record, "name", SAFE)
        checksum = require_text(record, "sha256", HASH)
        map_hash = require_text(record, "mapSha256", HASH)
        size = record.get("bytes")
        if type(size) is not int or not 1 <= size <= MAX_ASSET:
            raise ValueError("invalid installer size")
        rel = f"releases/{tag}/{name}"
        entry = (RELEASES + f"{tag}/{name}", checksum, size)
        if rel in files and files[rel] != entry:
            raise ValueError("conflicting installer metadata")
        files[rel] = entry
        maps = f"maps/{map_hash}.gz"
        files[maps] = (RAW + maps, map_hash, None)
    return files


def verify_existing(path, checksum, size):
    if not path.is_file() or (size is not None and path.stat().st_size != size):
        return False
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest() == checksum


def stage_file(path, url, checksum, size):
    limit = size if size is not None else 2 << 20
    if shutil.disk_usage(ROOT).free < MIN_FREE + limit:
        raise OSError("insufficient free disk for update mirror")
    digest = hashlib.sha256()
    count = 0
    with tempfile.NamedTemporaryFile(dir=ROOT / "staging", delete=False) as target:
        pending = Path(target.name)
        try:
            with get(url) as source:
                while payload := source.read(256 << 10):
                    count += len(payload)
                    if count > limit:
                        raise ValueError("oversized update file")
                    digest.update(payload)
                    target.write(payload)
            if digest.hexdigest() != checksum or (size is not None and count != size):
                raise ValueError("update file did not match published checksum or size")
            target.flush()
            os.fsync(target.fileno())
            path.parent.mkdir(parents=True, exist_ok=True)
            pending.chmod(0o644)
            os.replace(pending, path)
        finally:
            pending.unlink(missing_ok=True)


def sync():
    public = ROOT / "public"
    index = public / "channels.json"
    with get(RAW + "channels.json") as reply:
        content = reply.read((256 << 10) + 1)
    if len(content) > 256 << 10:
        raise ValueError("update catalog is oversized")
    files = files_for(json.loads(content))
    old = files_for(json.loads(index.read_bytes())) if index.is_file() else {}
    now = time.time()
    # Keep the previous files available to downloads that already started.
    for name in old.keys() - files.keys():
        path = public / name
        if path.is_file():
            os.utime(path, (now, now))
    for name, entry in files.items():
        source, checksum, size = entry
        path = public / name
        if old.get(name) == entry and path.is_file() and (
            size is None or path.stat().st_size == size
        ):
            continue
        if not verify_existing(path, checksum, size):
            stage_file(path, source, checksum, size)
            print(f"Verified {name}", flush=True)
    if not index.is_file() or content != index.read_bytes():
        pending = ROOT / "staging" / "channels.pending"
        pending.write_bytes(content)
        pending.chmod(0o644)
        os.replace(pending, index)
    for dirname in ("maps", "releases"):
        for path in (public / dirname).rglob("*"):
            if path.is_file() and path.relative_to(public).as_posix() not in files and path.stat().st_mtime < now - RETAIN:
                path.unlink()
    print(f"Official update catalog verified with {len(files)} files", flush=True)


if __name__ == "__main__":
    with (ROOT / "sync.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        sync()
