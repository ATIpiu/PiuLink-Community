#!/usr/bin/env python3
"""Synchronize the public update catalog, signature, and block maps verbatim."""
import hashlib
import json
import os
from pathlib import Path
import re
import sys
import tempfile
from urllib.request import HTTPRedirectHandler, Request, build_opener

ROOT = Path("/srv/piulink-update-catalog")
BASE_URL = "https://raw.githubusercontent.com/ATIpiu/PiuLink-Community/refs/heads/main/updates/"
CATALOG = BASE_URL + "channels.json"
CATALOG_SIG = BASE_URL + "channels.json.sig"
CATALOG_SIGNATURE_DOMAIN = b"piulink-update-catalog-v1\n"
CATALOG_SIGNING_PUBLIC_KEY_HEX = os.environ.get(
    "PIULINK_CATALOG_PUBLIC_KEY_HEX",
    "28efaf4b602229c16a1396184a14a0dbfd0c4913301260020cf6d3796bb987c1",
)
LIMIT = 256 << 10
SIG_LIMIT = 256
MAP_LIMIT = 2 << 20
SAFE = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,150}")
HASH = re.compile(r"[a-f0-9]{64}")
SIG = re.compile(r"[a-f0-9]{128}")
PUBKEY = re.compile(r"[a-f0-9]{64}")
VERSION = re.compile(r"(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)")

# Pure-Python RFC 8032 Ed25519 verification constants (stdlib-only fallback).
_ED25519_P = (1 << 255) - 19
_ED25519_L = (1 << 252) + 27742317777372353535851937790883648493
_ED25519_D = (-121665 * pow(121666, -1, _ED25519_P)) % _ED25519_P
_ED25519_I = pow(2, (_ED25519_P - 1) // 4, _ED25519_P)
_ED25519_BY = (4 * pow(5, -1, _ED25519_P)) % _ED25519_P
_ED25519_BX = 15112221349535400772501151409588531511454012693041857206046113283949847762202
_ED25519_B = (_ED25519_BX, _ED25519_BY, 1, (_ED25519_BX * _ED25519_BY) % _ED25519_P)


def _ed25519_point_add(p1, p2):
    x1, y1, z1, t1 = p1
    x2, y2, z2, t2 = p2
    p = _ED25519_P
    a = ((y1 - x1) * (y2 - x2)) % p
    b = ((y1 + x1) * (y2 + x2)) % p
    c = (2 * _ED25519_D * t1 * t2) % p
    d = (2 * z1 * z2) % p
    e = (b - a) % p
    f = (d - c) % p
    g = (d + c) % p
    h = (b + a) % p
    return ((e * f) % p, (g * h) % p, (f * g) % p, (e * h) % p)


def _ed25519_scalar_mul(point, scalar):
    acc = (0, 1, 1, 0)
    addend = point
    while scalar > 0:
        if scalar & 1:
            acc = _ed25519_point_add(acc, addend)
        addend = _ed25519_point_add(addend, addend)
        scalar >>= 1
    return acc


def _ed25519_point_equal(p1, p2):
    x1, y1, z1, _ = p1
    x2, y2, z2, _ = p2
    p = _ED25519_P
    return ((x1 * z2 - x2 * z1) % p == 0) and ((y1 * z2 - y2 * z1) % p == 0)


def _ed25519_decode_point(raw):
    if len(raw) != 32:
        raise ValueError("invalid Ed25519 point length")
    p = _ED25519_P
    y_int = int.from_bytes(raw, "little")
    sign = (y_int >> 255) & 1
    y = y_int & ((1 << 255) - 1)
    if y >= p:
        raise ValueError("non-canonical Ed25519 y coordinate")
    y2 = (y * y) % p
    u = (y2 - 1) % p
    v = (_ED25519_D * y2 + 1) % p
    v3 = (v * v * v) % p
    v7 = (v3 * v3 * v) % p
    x = (u * v3 * pow((u * v7) % p, (p - 5) // 8, p)) % p
    if (v * x * x) % p != u:
        x = (x * _ED25519_I) % p
        if (v * x * x) % p != u:
            raise ValueError("point is not on Ed25519 curve")
    if x == 0 and sign == 1:
        raise ValueError("non-canonical zero x coordinate")
    if (x & 1) != sign:
        x = p - x
    return (x, y, 1, (x * y) % p)


def _verify_ed25519_pure_python(public_key_bytes, message, sig_bytes):
    if len(public_key_bytes) != 32 or len(sig_bytes) != 64:
        raise ValueError("invalid Ed25519 key or signature length")
    r_bytes = sig_bytes[:32]
    s = int.from_bytes(sig_bytes[32:], "little")
    if s >= _ED25519_L:
        raise ValueError("non-canonical Ed25519 scalar S")
    a_point = _ed25519_decode_point(public_key_bytes)
    r_point = _ed25519_decode_point(r_bytes)
    k = int.from_bytes(hashlib.sha512(r_bytes + public_key_bytes + message).digest(), "little") % _ED25519_L
    lhs = _ed25519_scalar_mul(_ED25519_B, s)
    rhs = _ed25519_point_add(r_point, _ed25519_scalar_mul(a_point, k))
    if not _ed25519_point_equal(lhs, rhs):
        raise ValueError("Ed25519 signature verification failed")


def verify_ed25519(public_key_bytes, message, sig_bytes):
    """Verify an Ed25519 signature using cryptography/nacl if available, else pure-Python RFC 8032."""
    try:
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
    except ImportError:
        Ed25519PublicKey = None

    if Ed25519PublicKey is not None:
        try:
            Ed25519PublicKey.from_public_bytes(public_key_bytes).verify(sig_bytes, message)
            return
        except Exception as exc:
            raise ValueError("Ed25519 signature verification failed") from exc

    try:
        from nacl.signing import VerifyKey
    except ImportError:
        VerifyKey = None

    if VerifyKey is not None:
        try:
            VerifyKey(public_key_bytes).verify(message, sig_bytes)
            return
        except Exception as exc:
            raise ValueError("Ed25519 signature verification failed") from exc

    _verify_ed25519_pure_python(public_key_bytes, message, sig_bytes)


def verify_catalog_signature(raw_catalog, raw_sig, public_key_hex=CATALOG_SIGNING_PUBLIC_KEY_HEX):
    if not raw_sig:
        raise ValueError("empty catalog signature")
    try:
        sig_text = raw_sig.decode("ascii").strip()
    except UnicodeDecodeError as exc:
        raise ValueError("invalid catalog signature encoding") from exc
    if not SIG.fullmatch(sig_text):
        raise ValueError("invalid catalog signature format")
    key_text = (public_key_hex or "").strip().lower()
    if not PUBKEY.fullmatch(key_text):
        raise ValueError("invalid catalog signing public key format")
    sig_bytes = bytes.fromhex(sig_text)
    public_key_bytes = bytes.fromhex(key_text)
    message = CATALOG_SIGNATURE_DOMAIN + raw_catalog
    verify_ed25519(public_key_bytes, message, sig_bytes)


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


def publish_catalog_pair(root, raw_catalog, raw_sig, public_key_hex=CATALOG_SIGNING_PUBLIC_KEY_HEX):
    verify_catalog_signature(raw_catalog, raw_sig, public_key_hex)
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
    pair_digest = hashlib.sha256(raw_catalog + b"\n" + raw_sig).hexdigest()[:16]
    snapshots_dir = root / ".snapshots"
    snapshots_dir.mkdir(parents=True, exist_ok=True)
    snapshot = snapshots_dir / pair_digest
    if not snapshot.exists():
        staging = Path(tempfile.mkdtemp(prefix=".stage-", dir=snapshots_dir))
        try:
            (staging / "channels.json").write_bytes(raw_catalog)
            (staging / "channels.json.sig").write_bytes(raw_sig)
            verify_catalog_signature(
                (staging / "channels.json").read_bytes(),
                (staging / "channels.json.sig").read_bytes(),
                public_key_hex,
            )
            os.replace(staging, snapshot)
        finally:
            if staging.exists():
                for p in staging.iterdir():
                    p.unlink(missing_ok=True)
                staging.rmdir()
    else:
        verify_catalog_signature(
            (snapshot / "channels.json").read_bytes(),
            (snapshot / "channels.json.sig").read_bytes(),
            public_key_hex,
        )

    active_link = root / ".active"
    can_symlink = os.name != "nt"
    if can_symlink:
        tmp_active = root / f".active.tmp.{os.getpid()}"
        tmp_active.unlink(missing_ok=True)
        try:
            os.symlink(f".snapshots/{pair_digest}", tmp_active)
            # Single atomic rename swaps both channels.json and channels.json.sig together.
            os.replace(tmp_active, active_link)
            for name in ("channels.json", "channels.json.sig"):
                target_link = root / name
                desired = f".active/{name}"
                if not target_link.is_symlink() or os.readlink(target_link) != desired:
                    tmp_entry = root / f".{name}.link.tmp.{os.getpid()}"
                    tmp_entry.unlink(missing_ok=True)
                    os.symlink(desired, tmp_entry)
                    os.replace(tmp_entry, target_link)
        except OSError:
            tmp_active.unlink(missing_ok=True)
            can_symlink = False

    if not can_symlink:
        prev_sig = sig_path.read_bytes() if sig_path.is_file() else None
        pending_sig = None
        pending_cat = None
        rollback_sig = None
        sig_replaced = False
        try:
            pending_sig = _write_temp_file(root, raw_sig)
            pending_cat = _write_temp_file(root, raw_catalog)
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

    # Prune old snapshots while preserving the active one.
    kept = sorted(
        (d for d in snapshots_dir.iterdir() if d.is_dir() and not d.name.startswith(".")),
        key=lambda d: d.stat().st_mtime,
        reverse=True,
    )
    for stale in kept[3:]:
        if stale.name != pair_digest:
            for f in stale.iterdir():
                f.unlink(missing_ok=True)
            stale.rmdir()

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
    verify_catalog_signature(raw_catalog, raw_sig)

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


def self_test(catalog_path=None, sig_path=None):
    """Run cryptographic self-tests against RFC 8032 vectors and optionally a catalog pair."""
    # RFC 8032 Section 7.1 TEST 1 (empty message)
    rfc_pk = bytes.fromhex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
    rfc_sig = bytes.fromhex(
        "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155"
        "5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"
    )
    _verify_ed25519_pure_python(rfc_pk, b"", rfc_sig)
    verify_ed25519(rfc_pk, b"", rfc_sig)

    try:
        _verify_ed25519_pure_python(rfc_pk, b"tampered", rfc_sig)
    except ValueError:
        pass
    else:
        raise AssertionError("pure-Python Ed25519 accepted tampered RFC 8032 message")

    if catalog_path is None:
        repo_updates = Path(__file__).resolve().parents[2] / "updates"
        catalog_path = repo_updates / "channels.json"
        sig_path = repo_updates / "channels.json.sig"
    else:
        catalog_path = Path(catalog_path)
        sig_path = Path(sig_path) if sig_path else Path(str(catalog_path) + ".sig")

    raw_catalog = catalog_path.read_bytes()
    raw_sig = sig_path.read_bytes()

    # 1. Valid catalog + signature must pass both active backend and pure-Python verifier.
    verify_catalog_signature(raw_catalog, raw_sig)
    _verify_ed25519_pure_python(
        bytes.fromhex(CATALOG_SIGNING_PUBLIC_KEY_HEX),
        CATALOG_SIGNATURE_DOMAIN + raw_catalog,
        bytes.fromhex(raw_sig.decode("ascii").strip()),
    )

    # 2. Tampered catalog must be rejected.
    tampered_catalog = raw_catalog + b" "
    try:
        verify_catalog_signature(tampered_catalog, raw_sig)
    except ValueError:
        pass
    else:
        raise AssertionError("verify_catalog_signature accepted tampered catalog")

    # 3. Tampered signature must be rejected.
    sig_hex = raw_sig.decode("ascii").strip()
    flipped_char = "0" if sig_hex[0] != "0" else "1"
    tampered_sig = (flipped_char + sig_hex[1:] + "\n").encode("ascii")
    try:
        verify_catalog_signature(raw_catalog, tampered_sig)
    except ValueError:
        pass
    else:
        raise AssertionError("verify_catalog_signature accepted tampered signature")

    # 4. publish_catalog_pair must publish valid pair and reject tampered pair without writing.
    with tempfile.TemporaryDirectory() as tmpdir:
        tmp = Path(tmpdir)
        try:
            publish_catalog_pair(tmp, tampered_catalog, raw_sig)
        except ValueError:
            pass
        else:
            raise AssertionError("publish_catalog_pair accepted tampered catalog")
        assert not (tmp / "channels.json").exists()
        assert not (tmp / "channels.json.sig").exists()

        cat_changed, sig_changed = publish_catalog_pair(tmp, raw_catalog, raw_sig)
        assert cat_changed and sig_changed
        assert (tmp / "channels.json").read_bytes() == raw_catalog
        assert (tmp / "channels.json.sig").read_bytes() == raw_sig

    print("update-mirror Ed25519 self-test passed")


if __name__ == "__main__":
    if len(sys.argv) >= 2 and sys.argv[1] == "--self-test":
        cat_arg = sys.argv[2] if len(sys.argv) >= 3 else None
        sig_arg = sys.argv[3] if len(sys.argv) >= 4 else None
        self_test(cat_arg, sig_arg)
    else:
        sync()
