#!/usr/bin/env python3
"""Synchronize the public update catalog, signature, and block maps verbatim."""
import hashlib
import json
import os
from pathlib import Path
import re
import tempfile
from urllib.request import HTTPRedirectHandler, Request, build_opener

ROOT = Path("/srv/piulink-update-catalog")
BASE_URL = "https://raw.githubusercontent.com/ATIpiu/PiuLink-Community/refs/heads/main/updates/"
CATALOG = BASE_URL + "channels.json"
CATALOG_SIG = BASE_URL + "channels.json.sig"
LIMIT = 256 << 10
SIG_LIMIT = 256
MAP_LIMIT = 2 << 20
SAFE = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,150}")
HASH = re.compile(r"[a-f0-9]{64}")
SIG = re.compile(r"[a-f0-9]{128}")
VERSION = re.compile(r"(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)")


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def field(record, key, pattern):
    value = record.get(key)
    if not isinstance(value, str) or not pattern.fullmatch(value) or value.endswith("."):
        raise ValueError(f"invalid catalog {key}")
    return value


def fetch_bytes(opener, url, limit):
    request = Request(
        url,
        headers={
            "User-Agent": "PiuLink-update-catalog/1",
            "Accept-Encoding": "identity",
        },
    )
    with opener.open(request, timeout=15) as response:
        raw = response.read(limit + 1)
    if len(raw) > limit:
        raise ValueError(f"oversized response from {url}")
    return raw


def sha256_hex(data):
    return hashlib.sha256(data).hexdigest()


def _write_temp_file(directory, data):
    with tempfile.NamedTemporaryFile(dir=directory, delete=False) as output:
        pending = Path(output.name)
        try:
            output.write(data)
            output.flush()
            os.fsync(output.fileno())
            pending.chmod(0o644)
        except Exception:
            pending.unlink(missing_ok=True)
            raise
    return pending


def write_atomic(path, data):
    if path.is_file() and path.read_bytes() == data:
        return False
    path.parent.mkdir(parents=True, exist_ok=True)
    pending = _write_temp_file(path.parent, data)
    try:
        os.replace(pending, path)
    finally:
        pending.unlink(missing_ok=True)
    return True


def publish_catalog_pair(root, raw_catalog, raw_sig):
    if not raw_sig or not SIG.fullmatch(raw_sig.decode("ascii").strip()):
        raise ValueError("invalid catalog signature format")
    parsed = json.loads(raw_catalog)
    if not isinstance(parsed, dict) or not 1 <= len(parsed) <= 64:
        raise ValueError("invalid catalog")

    cat_path = root / "channels.json"
    sig_path = root / "channels.json.sig"
    cat_changed = not (cat_path.is_file() and cat_path.read_bytes() == raw_catalog)
    sig_changed = not (sig_path.is_file() and sig_path.read_bytes() == raw_sig)
    if not cat_changed and not sig_changed:
        return False, False

    root.mkdir(parents=True, exist_ok=True)
    prev_sig = sig_path.read_bytes() if sig_path.is_file() else None
    pending_sig = None
    pending_cat = None
    rollback_sig = None
    sig_replaced = False
    try:
        pending_sig = _write_temp_file(root, raw_sig)
        pending_cat = _write_temp_file(root, raw_catalog)

        # Re-verify staged artifacts before swapping into place.
        if not pending_sig.read_bytes().strip():
            raise ValueError("staged signature is empty")
        json.loads(pending_cat.read_bytes())

        if prev_sig is not None and sig_changed:
            rollback_sig = _write_temp_file(root, prev_sig)

        if sig_changed:
            os.replace(pending_sig, sig_path)
            pending_sig = None
            sig_replaced = True
        if cat_changed:
            os.replace(pending_cat, cat_path)
            pending_cat = None
    except Exception:
        if sig_replaced:
            if rollback_sig is not None:
                try:
                    os.replace(rollback_sig, sig_path)
                    rollback_sig = None
                except OSError:
                    pass
            else:
                sig_path.unlink(missing_ok=True)
        raise
    finally:
        if pending_sig is not None:
            pending_sig.unlink(missing_ok=True)
        if pending_cat is not None:
            pending_cat.unlink(missing_ok=True)
        if rollback_sig is not None:
            rollback_sig.unlink(missing_ok=True)

    return cat_changed, sig_changed


def sync():
    opener = build_opener(NoRedirect())
    raw_catalog = fetch_bytes(opener, CATALOG, LIMIT)
    catalog = json.loads(raw_catalog)
    if not isinstance(catalog, dict) or not 1 <= len(catalog) <= 64:
        raise ValueError("invalid catalog")
    map_hashes = set()
    for channel, release in catalog.items():
        if not SAFE.fullmatch(channel) or channel.endswith(".") or not isinstance(release, dict):
            raise ValueError("invalid update channel")
        field(release, "version", VERSION)
        field(release, "tag", SAFE)
        field(release, "name", SAFE)
        field(release, "sha256", HASH)
        map_hash = field(release, "mapSha256", HASH)
        length = release.get("bytes")
        if type(length) is not int or not 1 <= length <= 1 << 30:
            raise ValueError("invalid installer size")
        map_hashes.add(map_hash)

    raw_sig = fetch_bytes(opener, CATALOG_SIG, SIG_LIMIT)
    if not SIG.fullmatch(raw_sig.decode("ascii").strip()):
        raise ValueError("invalid catalog signature format")

    maps_written = 0
    for map_hash in sorted(map_hashes):
        map_path = ROOT / "maps" / f"{map_hash}.gz"
        if map_path.is_file() and sha256_hex(map_path.read_bytes()) == map_hash:
            continue
        map_data = fetch_bytes(opener, f"{BASE_URL}maps/{map_hash}.gz", MAP_LIMIT)
        if sha256_hex(map_data) != map_hash:
            raise ValueError(f"block map digest mismatch for {map_hash}")
        if write_atomic(map_path, map_data):
            maps_written += 1

    # Publish verbatim bytes so the Ed25519 signature over channels.json stays valid.
    cat_changed, sig_changed = publish_catalog_pair(ROOT, raw_catalog, raw_sig)
    if cat_changed or sig_changed or maps_written:
        print(
            f"Published {len(catalog)} channels ({len(raw_catalog)} bytes verbatim), "
            f"sig_updated={sig_changed}, maps_updated={maps_written}; no release files transferred"
        )


if __name__ == "__main__":
    sync()
