#!/usr/bin/env python3
"""Memthena self-update: signed manifest check, verified install, rollback.

Runs when a user types `memthena update ...` or when the daily per-user job
(LaunchAgent, systemd --user timer or crontab line) runs `update apply
--scheduled`; no other command contacts the network.  See README "Updates".

Trust: the manifest is signed with minisign (Ed25519).  The public key is
pinned below at build time.  Every artifact is checked against the sha256 and
size in the signed manifest before anything is unpacked.  Installs are
per-user only: ~/.local/lib/llm-brain/<version> plus the ~/.local/bin
launchers.  Host plugins (Codex, Claude, Gemini, Hermes profiles) are never
touched; they keep their own update paths.

Standard library only; Python 3.8+.
"""
from __future__ import annotations

import base64
import contextlib
import datetime as dt
import fcntl
import hashlib
import ipaddress
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.parse

# >>> memthena-compat
# Former LLM_BRAIN_* settings fill unset MEMTHENA_* ones (MEMTHENA_* wins), the
# same rule as the CLI, for when this module is entered without the CLI.
for _name, _value in list(os.environ.items()):
    if _name.startswith("LLM_BRAIN_") and len(_name) > 10:
        if _value and not os.environ.get("MEMTHENA_" + _name[10:]):
            os.environ["MEMTHENA_" + _name[10:]] = _value
# <<< memthena-compat

# ---------------------------------------------------------------------------
# Pinned release keys (minisign public-key lines, the base64 line only).
# The key id is bytes 2-10 of the decoded line (parse_public_key extracts it).
# An empty list means this build cannot verify any manifest, by design.
# Several keys allow rotation: pin the new key in a release signed by the
# old one, then drop the old one.
PINNED_PUBLIC_KEYS: list = [
    # Production memthena.com key, created 2026-11-30; key id c027ba01f20c8817.
    "RWTAJ7oB8gyIF8hm0NLT1YUp6l8KqxTiZwj1VTjkTPxSmJpFrdDiA5oe",
]

DEFAULT_MANIFEST_URL = "https://memthena.com/stable/update-manifest.json"
USER_AGENT = "memthena-update/1"
FORMAT = "memthena-update/v1"
CHANNEL = "stable"
MANIFEST_MAX = 64 * 1024
SIGNATURE_MAX = 4 * 1024
ARTIFACT_MAX = 256 * 1024 * 1024
MAX_VALIDITY = dt.timedelta(days=90)
CLOCK_SKEW = dt.timedelta(minutes=10)
ARTIFACT_KINDS = ("standalone", "plugin", "hermes")
EXIT_USAGE, EXIT_DATA, EXIT_NOINPUT, EXIT_UNAVAILABLE, EXIT_SOFTWARE, EXIT_TEMPFAIL = 64, 65, 66, 69, 70, 75


class UpdateError(Exception):
    def __init__(self, code: int, message: str):
        super().__init__(message)
        self.code = code


# ---------------------------------------------------------------------------
# Ed25519 (RFC 8032), pure Python.  Verification is what the client needs;
# sign() exists for the test signer and is never used with a real key here.
_P = 2 ** 255 - 19
_L = 2 ** 252 + 27742317777372353535851937790883648493
_D = -121665 * pow(121666, _P - 2, _P) % _P
_SQRT_M1 = pow(2, (_P - 1) // 4, _P)


def _inv(x):
    return pow(x, _P - 2, _P)


def _add(p, q):
    x1, y1, z1, t1 = p
    x2, y2, z2, t2 = q
    a = (y1 - x1) * (y2 - x2) % _P
    b = (y1 + x1) * (y2 + x2) % _P
    c = 2 * t1 * t2 * _D % _P
    d = 2 * z1 * z2 % _P
    e, f, g, h = b - a, d - c, d + c, b + a
    return (e * f % _P, g * h % _P, f * g % _P, e * h % _P)


def _mul(s, p):
    q = (0, 1, 1, 0)
    while s > 0:
        if s & 1:
            q = _add(q, p)
        p = _add(p, p)
        s >>= 1
    return q


def _same(p, q):
    return (p[0] * q[2] - q[0] * p[2]) % _P == 0 and (p[1] * q[2] - q[1] * p[2]) % _P == 0


def _recover_x(y, sign):
    if y >= _P:
        return None
    x2 = (y * y - 1) * _inv(_D * y * y + 1) % _P
    if x2 == 0:
        return None if sign else 0
    x = pow(x2, (_P + 3) // 8, _P)
    if (x * x - x2) % _P:
        x = x * _SQRT_M1 % _P
    if (x * x - x2) % _P:
        return None
    if (x & 1) != sign:
        x = _P - x
    return x


_GY = 4 * _inv(5) % _P
_GX = _recover_x(_GY, 0)
_G = (_GX, _GY, 1, _GX * _GY % _P)


def _compress(p):
    zi = _inv(p[2])
    x, y = p[0] * zi % _P, p[1] * zi % _P
    return int.to_bytes(y | ((x & 1) << 255), 32, "little")


def _decompress(s):
    if len(s) != 32:
        return None
    y = int.from_bytes(s, "little")
    sign = y >> 255
    y &= (1 << 255) - 1
    x = _recover_x(y, sign)
    return None if x is None else (x, y, 1, x * y % _P)


def _h(*parts):
    return int.from_bytes(hashlib.sha512(b"".join(parts)).digest(), "little")


def _expand(seed):
    digest = hashlib.sha512(seed).digest()
    a = int.from_bytes(digest[:32], "little")
    a &= (1 << 254) - 8
    a |= 1 << 254
    return a, digest[32:]


def ed25519_public(seed: bytes) -> bytes:
    return _compress(_mul(_expand(seed)[0], _G))


def ed25519_sign(seed: bytes, message: bytes) -> bytes:
    a, prefix = _expand(seed)
    public = _compress(_mul(a, _G))
    r = _h(prefix, message) % _L
    rs = _compress(_mul(r, _G))
    s = (r + _h(rs, public, message) % _L * a) % _L
    return rs + int.to_bytes(s, 32, "little")


def ed25519_verify(public: bytes, message: bytes, signature: bytes) -> bool:
    if len(public) != 32 or len(signature) != 64:
        return False
    a = _decompress(public)
    r = _decompress(signature[:32])
    if a is None or r is None:
        return False
    s = int.from_bytes(signature[32:], "little")
    if s >= _L:
        return False
    k = _h(signature[:32], public, message) % _L
    return _same(_mul(s, _G), _add(r, _mul(k, a)))


# ---------------------------------------------------------------------------
# minisign formats (https://jedisct1.github.io/minisign/).

def parse_public_key(text: str):
    """Return (key_id, public_key) from a minisign key line or .pub file."""
    lines = [line.strip() for line in text.strip().splitlines() if line.strip()]
    if lines and lines[0].startswith("untrusted comment:"):
        lines = lines[1:]
    if len(lines) != 1:
        raise UpdateError(EXIT_DATA, "public key: expected one base64 line")
    try:
        raw = base64.b64decode(lines[0], validate=True)
    except ValueError:
        raise UpdateError(EXIT_DATA, "public key: not base64") from None
    if len(raw) != 42 or raw[:2] != b"Ed":
        raise UpdateError(EXIT_DATA, "public key: not a minisign Ed25519 key")
    return raw[2:10], raw[10:]


def parse_signature(text: str):
    lines = text.splitlines()
    if len(lines) < 4 or not lines[0].startswith("untrusted comment:") or not lines[2].startswith("trusted comment: "):
        raise UpdateError(EXIT_DATA, "signature: not a minisign signature file")
    try:
        raw = base64.b64decode(lines[1].strip(), validate=True)
        global_sig = base64.b64decode(lines[3].strip(), validate=True)
    except ValueError:
        raise UpdateError(EXIT_DATA, "signature: not base64") from None
    if len(raw) != 74 or raw[:2] not in (b"Ed", b"ED") or len(global_sig) != 64:
        raise UpdateError(EXIT_DATA, "signature: unsupported minisign signature")
    trusted = lines[2][len("trusted comment: "):].encode("utf-8")
    return raw[:2], raw[2:10], raw[10:], trusted, global_sig


def minisign_verify(message: bytes, signature_text: str, keys) -> str:
    """Verify against the pinned keys; return the trusted comment."""
    alg, key_id, sig, trusted, global_sig = parse_signature(signature_text)
    matches = [public for kid, public in keys if kid == key_id]
    if not matches:
        raise UpdateError(EXIT_DATA, "signature: signed by a key this build does not trust")
    signed = hashlib.blake2b(message, digest_size=64).digest() if alg == b"ED" else message
    for public in matches:
        if ed25519_verify(public, signed, sig) and ed25519_verify(public, sig + trusted, global_sig):
            return trusted.decode("utf-8", "replace")
    raise UpdateError(EXIT_DATA, "signature: invalid (manifest was altered or not signed by the release key)")


def minisign_sign(message: bytes, seed: bytes, key_id: bytes, trusted_comment: str) -> str:
    """Write a prehashed (ED) minisign signature.  Test signer only."""
    sig = ed25519_sign(seed, hashlib.blake2b(message, digest_size=64).digest())
    trusted = trusted_comment.encode("utf-8")
    global_sig = ed25519_sign(seed, sig + trusted)
    return "untrusted comment: signature from memthena test key\n%s\ntrusted comment: %s\n%s\n" % (
        base64.b64encode(b"ED" + key_id + sig).decode(), trusted_comment, base64.b64encode(global_sig).decode())


def trusted_keys():
    override = os.environ.get("MEMTHENA_UPDATE_PUBKEY", "")
    if override:
        with open(override, encoding="utf-8") as handle:
            return [parse_public_key(handle.read())]
    return [parse_public_key(line) for line in PINNED_PUBLIC_KEYS]


# ---------------------------------------------------------------------------
# Paths, settings, state.

def _home():
    return os.path.expanduser("~")


def state_dir():
    return os.path.join(os.environ.get("XDG_STATE_HOME") or os.path.join(_home(), ".local", "state"), "llm-brain", "update")


def cache_dir():
    return os.path.join(os.environ.get("XDG_CACHE_HOME") or os.path.join(_home(), ".cache"), "llm-brain", "update")


def config_file():
    return os.path.join(os.environ.get("XDG_CONFIG_HOME") or os.path.join(_home(), ".config"), "llm-brain", "update.conf")


def install_root():
    return os.environ.get("MEMTHENA_STANDALONE_ROOT") or os.path.join(_home(), ".local", "lib", "llm-brain")


def bin_dir():
    return os.path.join(_home(), ".local", "bin")


def read_config():
    values = {}
    try:
        with open(config_file(), encoding="utf-8") as handle:
            for line in handle:
                line = line.split("#", 1)[0].strip()
                if "=" in line:
                    key, value = line.split("=", 1)
                    values[key.strip()] = value.strip()
    except FileNotFoundError:
        pass
    return values


def off_reason():
    """The one off switch: update.conf `updates=off`, or MEMTHENA_UPDATE=0.
    MEMTHENA_OFFLINE=1 (0.17) implies it."""
    if os.environ.get("MEMTHENA_OFFLINE", "").strip().lower() in ("1", "true", "yes", "on"):
        return "offline"
    if os.environ.get("MEMTHENA_UPDATE", "") in ("0", "off", "false", "no"):
        return "env"
    if read_config().get("updates", "on").lower() in ("off", "0", "false", "no"):
        return "config"
    return ""


def write_config_switch(value: str):
    path = config_file()
    os.makedirs(os.path.dirname(path), mode=0o700, exist_ok=True)
    body = ("# Memthena update switch. `off` stops every update network call.\n"
            "# Set by `memthena update off|on`; see README \"Updates\".\nupdates=%s\n" % value)
    _atomic_write(path, body.encode())


def _atomic_write(path, data: bytes):
    os.makedirs(os.path.dirname(path), mode=0o700, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=os.path.dirname(path), prefix=".tmp.")
    try:
        with os.fdopen(fd, "wb") as handle:
            handle.write(data)
            handle.flush()
            os.fsync(handle.fileno())
        os.chmod(tmp, 0o600)
        os.replace(tmp, path)
    except BaseException:
        with contextlib.suppress(FileNotFoundError):
            os.unlink(tmp)
        raise


def load_state():
    try:
        with open(os.path.join(state_dir(), "state.json"), encoding="utf-8") as handle:
            data = json.load(handle)
        return data if isinstance(data, dict) else {}
    except FileNotFoundError:
        return {}
    except ValueError:
        raise UpdateError(EXIT_DATA, "update state file is damaged; move it aside to reset") from None


def save_state(state):
    _atomic_write(os.path.join(state_dir(), "state.json"), (json.dumps(state, indent=2, sort_keys=True) + "\n").encode())


def log(action, **fields):
    os.makedirs(state_dir(), mode=0o700, exist_ok=True)
    path = os.path.join(state_dir(), "update.log")
    line = "%s action=%s %s\n" % (_now().strftime("%Y-%m-%dT%H:%M:%SZ"), action,
                                  " ".join("%s=%s" % (k, v) for k, v in sorted(fields.items())))
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)
    with os.fdopen(fd, "a", encoding="utf-8") as handle:
        handle.write(line)


@contextlib.contextmanager
def update_lock():
    os.makedirs(state_dir(), mode=0o700, exist_ok=True)
    fd = os.open(os.path.join(state_dir(), "lock"), os.O_RDWR | os.O_CREAT, 0o600)
    try:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError:
            raise UpdateError(EXIT_TEMPFAIL, "another update is running for this user") from None
        yield
    finally:
        os.close(fd)


def _now():
    override = os.environ.get("MEMTHENA_UPDATE_NOW", "")  # tests only
    if override:
        return _parse_time(override, "MEMTHENA_UPDATE_NOW")
    return dt.datetime.now(dt.timezone.utc)


# ---------------------------------------------------------------------------
# Network: curl only, nothing but a plain GET.

def _is_loopback(host):
    if host == "localhost":
        return True
    try:
        return ipaddress.ip_address(host).is_loopback
    except ValueError:
        return False


def check_url(url, what):
    parts = urllib.parse.urlsplit(url)
    if parts.username or parts.password:
        raise UpdateError(EXIT_DATA, "%s URL must not contain credentials" % what)
    if parts.query or parts.fragment:
        raise UpdateError(EXIT_DATA, "%s URL must not carry a query or fragment" % what)
    if parts.scheme == "https" and parts.hostname:
        return "https"
    if parts.scheme == "http" and parts.hostname and _is_loopback(parts.hostname):
        return "http"  # local test servers only
    raise UpdateError(EXIT_DATA, "%s URL must be https" % what)


def fetch(url, dest, limit, what):
    """GET url into dest.  Request = method, path, Host, User-Agent, Accept."""
    scheme = check_url(url, what)
    curl = shutil.which("curl")
    if not curl:
        raise UpdateError(EXIT_UNAVAILABLE, "curl is required for updates")
    command = [curl, "-q", "--silent", "--show-error", "--fail", "--location", "--max-redirs", "5",
               "--proto", "=" + scheme, "--proto-redir", "=https", "--max-filesize", str(limit),
               "--connect-timeout", "15", "--max-time", "600", "--user-agent", USER_AGENT,
               "--output", dest, "--", url]
    env = {k: v for k, v in os.environ.items() if not k.startswith(("CURL_", "SSLKEYLOG"))}
    result = subprocess.run(command, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                            stderr=subprocess.PIPE, check=False)
    if result.returncode != 0:
        with contextlib.suppress(FileNotFoundError):
            os.unlink(dest)
        detail = result.stderr.decode("utf-8", "replace").strip().splitlines()
        raise UpdateError(EXIT_UNAVAILABLE, "%s download failed (%s)" % (what, detail[-1] if detail else "curl %d" % result.returncode))
    if os.path.getsize(dest) > limit:
        os.unlink(dest)
        raise UpdateError(EXIT_DATA, "%s is larger than allowed" % what)


# ---------------------------------------------------------------------------
# Manifest.

_VERSION_RE = re.compile(r"^(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})$")
_TIME_RE = re.compile(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$")
_NAME_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$")
_TOP_FIELDS = {"format", "channel", "sequence", "version", "published_at", "expires_at", "artifacts", "notes"}
_ARTIFACT_FIELDS = {"kind", "name", "url", "sha256", "size"}


def version_key(text):
    match = _VERSION_RE.match(text or "")
    if not match:
        raise UpdateError(EXIT_DATA, "version must look like 1.2.3")
    return tuple(int(part) for part in match.groups())


def _parse_time(text, field):
    if not isinstance(text, str) or not _TIME_RE.match(text):
        raise UpdateError(EXIT_DATA, "manifest %s must be UTC like 2026-12-01T00:00:00Z" % field)
    return dt.datetime.strptime(text, "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=dt.timezone.utc)


def validate_manifest(raw: bytes, now):
    try:
        manifest = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, ValueError):
        raise UpdateError(EXIT_DATA, "manifest is not valid JSON") from None
    if not isinstance(manifest, dict):
        raise UpdateError(EXIT_DATA, "manifest must be a JSON object")
    unknown = set(manifest) - _TOP_FIELDS
    missing = (_TOP_FIELDS - {"notes"}) - set(manifest)
    if unknown or missing:
        raise UpdateError(EXIT_DATA, "manifest fields wrong (unknown=%s missing=%s)" % (",".join(sorted(unknown)) or "-", ",".join(sorted(missing)) or "-"))
    if manifest["format"] != FORMAT:
        raise UpdateError(EXIT_DATA, "manifest format is not %s" % FORMAT)
    if manifest["channel"] != CHANNEL:
        raise UpdateError(EXIT_DATA, "manifest channel is not %s" % CHANNEL)
    seq = manifest["sequence"]
    if not isinstance(seq, int) or isinstance(seq, bool) or seq <= 0:
        raise UpdateError(EXIT_DATA, "manifest sequence must be a positive integer")
    version_key(manifest["version"])
    published = _parse_time(manifest["published_at"], "published_at")
    expires = _parse_time(manifest["expires_at"], "expires_at")
    if published - CLOCK_SKEW > now:
        raise UpdateError(EXIT_DATA, "manifest is published in the future (check the clock)")
    if expires <= now:
        raise UpdateError(EXIT_DATA, "manifest has expired")
    if expires <= published or expires - published > MAX_VALIDITY:
        raise UpdateError(EXIT_DATA, "manifest validity must be under 90 days")
    if "notes" in manifest and (not isinstance(manifest["notes"], str) or len(manifest["notes"]) > 4000):
        raise UpdateError(EXIT_DATA, "manifest notes must be text under 4000 characters")
    artifacts = manifest["artifacts"]
    if not isinstance(artifacts, list) or not artifacts or len(artifacts) > 8:
        raise UpdateError(EXIT_DATA, "manifest artifacts must be a short non-empty list")
    kinds = set()
    for item in artifacts:
        if not isinstance(item, dict) or set(item) != _ARTIFACT_FIELDS:
            raise UpdateError(EXIT_DATA, "manifest artifact fields must be exactly %s" % ",".join(sorted(_ARTIFACT_FIELDS)))
        if item["kind"] not in ARTIFACT_KINDS or item["kind"] in kinds:
            raise UpdateError(EXIT_DATA, "manifest artifact kind is unknown or repeated")
        kinds.add(item["kind"])
        if not isinstance(item["name"], str) or not _NAME_RE.match(item["name"]):
            raise UpdateError(EXIT_DATA, "manifest artifact name is unsafe")
        if not isinstance(item["sha256"], str) or not re.match(r"^[0-9a-f]{64}$", item["sha256"]):
            raise UpdateError(EXIT_DATA, "manifest artifact sha256 must be 64 lowercase hex characters")
        size = item["size"]
        if not isinstance(size, int) or isinstance(size, bool) or not 0 < size <= ARTIFACT_MAX:
            raise UpdateError(EXIT_DATA, "manifest artifact size is out of range")
        if not isinstance(item["url"], str):
            raise UpdateError(EXIT_DATA, "manifest artifact url must be text")
        check_url(item["url"], "artifact")
    return manifest


def manifest_url():
    return os.environ.get("MEMTHENA_UPDATE_URL") or DEFAULT_MANIFEST_URL


def require_keys():
    keys = trusted_keys()
    if not keys:
        raise UpdateError(EXIT_UNAVAILABLE, "this build has no pinned release key, so it cannot verify updates")
    return keys


def fetch_verified_manifest(work):
    """Fetch the manifest and its .minisig, verify, apply anti-replay."""
    keys = require_keys()
    url = manifest_url()
    manifest_path = os.path.join(work, "update-manifest.json")
    sig_path = manifest_path + ".minisig"
    fetch(url, manifest_path, MANIFEST_MAX, "manifest")
    fetch(url + ".minisig", sig_path, SIGNATURE_MAX, "manifest signature")
    with open(manifest_path, "rb") as handle:
        raw = handle.read()
    with open(sig_path, encoding="utf-8", errors="replace") as handle:
        signature = handle.read()
    minisign_verify(raw, signature, keys)          # signature first, then parse
    manifest = validate_manifest(raw, _now())
    digest = hashlib.sha256(raw).hexdigest()
    state = load_state()
    last_seq = int(state.get("last_sequence", 0) or 0)
    if manifest["sequence"] < last_seq:
        raise UpdateError(EXIT_DATA, "manifest sequence %d is older than one already seen (%d): replay refused" % (manifest["sequence"], last_seq))
    if manifest["sequence"] == last_seq and state.get("last_manifest_sha256") not in (None, digest):
        raise UpdateError(EXIT_DATA, "manifest changed without a new sequence: refused")
    state.update(last_sequence=manifest["sequence"], last_manifest_sha256=digest,
                 last_check=_now().strftime("%Y-%m-%dT%H:%M:%SZ"))
    save_state(state)
    return manifest


# ---------------------------------------------------------------------------
# Install layout.

def _real(path):
    return os.path.realpath(path)


def managed_version(package_root):
    """Version folder name when package_root is a per-user standalone install."""
    root = _real(install_root())
    package = _real(package_root)
    if os.path.dirname(package) != root:
        return ""
    name = os.path.basename(package)
    try:
        version_key(name)
    except UpdateError:
        return ""
    return name


def _cli_in(version_dir):
# >>> memthena-compat
    # The full CLI ships under both names; older layouts have only llm-brain.
    for rel in ("bin/memthena", "memthena", "bin/llm-brain", "llm-brain"):
# <<< memthena-compat
        path = os.path.join(version_dir, rel)
        if os.path.isfile(path) and os.access(path, os.X_OK):
            return path
    return ""


def _launchers(version_dir):
    """(link path, target) pairs for a version folder."""
    pairs = []
    cli = _cli_in(version_dir)
# >>> memthena-compat
    if cli:  # both launcher names always point at the full CLI, never at a wrapper
        pairs.append((os.path.join(bin_dir(), "memthena"), cli))
        pairs.append((os.path.join(bin_dir(), "llm-brain"), cli))
    return pairs
# <<< memthena-compat


def _point_launchers(version_dir):
    os.makedirs(bin_dir(), exist_ok=True)
    for link, target in _launchers(version_dir):
        if os.path.lexists(link) and not os.path.islink(link):
            raise UpdateError(EXIT_TEMPFAIL, "refusing to replace a launcher that is not a symlink: ~/.local/bin/%s" % os.path.basename(link))
        tmp = "%s.update.%d" % (link, os.getpid())
        with contextlib.suppress(FileNotFoundError):
            os.unlink(tmp)
        os.symlink(target, tmp)
        os.replace(tmp, link)


def _safe_extract(archive, dest):
    """Unpack a release tarball: one top folder, regular files/dirs only."""
    with tarfile.open(archive, "r:gz") as tar:
        members = tar.getmembers()
        tops = set()
        for member in members:
            name = member.name
            parts = name.split("/")
            if name.startswith("/") or ".." in parts or "\\" in name or not parts[0]:
                raise UpdateError(EXIT_DATA, "artifact contains an unsafe path")
            if not (member.isfile() or member.isdir()):
                raise UpdateError(EXIT_DATA, "artifact contains a link or special file")
            tops.add(parts[0])
        if len(tops) != 1:
            raise UpdateError(EXIT_DATA, "artifact must contain one top-level folder")
        top = tops.pop()
        for member in members:
            target = os.path.join(dest, member.name)
            if member.isdir():
                os.makedirs(target, mode=0o755, exist_ok=True)
                continue
            os.makedirs(os.path.dirname(target), mode=0o755, exist_ok=True)
            source = tar.extractfile(member)
            with source, open(target, "wb") as out:
                shutil.copyfileobj(source, out)
            os.chmod(target, 0o755 if member.mode & 0o111 else 0o644)
        return os.path.join(dest, top)


def _sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def _runtime_dir(version):
    base = os.environ.get("XDG_DATA_HOME") or os.path.join(_home(), ".local", "share")
    return os.path.join(base, "llm-brain", "runtimes", version)


def _prepare_runtime(new_dir, old_dir, version, old_version):
    """Give the new version an OKF Python runtime without surprises.

    Same lock as the old version: copy the old runtime (no network).  No old
    runtime: nothing to do (the CLI uses python3, as before).  Changed lock:
    build a venv with `pip --require-hashes` (this contacts PyPI)."""
    old_rt, new_rt = _runtime_dir(old_version), _runtime_dir(version)
    if os.path.exists(new_rt) or not os.path.isdir(old_rt):
        return "kept"
    old_lock, new_lock = os.path.join(old_dir, "requirements-okf.lock"), os.path.join(new_dir, "requirements-okf.lock")
    stage = new_rt + ".update.%d" % os.getpid()
    if os.path.isfile(old_lock) and os.path.isfile(new_lock) and _sha256(old_lock) == _sha256(new_lock):
        shutil.copytree(old_rt, stage, symlinks=True)
        how = "copied"
    else:
        python = shutil.which("python3")
        if not python or not os.path.isfile(new_lock):
            return "skipped"
        subprocess.run([python, "-m", "venv", stage], check=True, stdout=subprocess.DEVNULL)
        subprocess.run([os.path.join(stage, "bin", "pip"), "install", "--quiet", "--require-hashes", "--no-binary", "PyYAML", "-r", new_lock], check=True)
        how = "built"
    os.replace(stage, new_rt)
    return how


def post_install_check(cli, version):
    """Run the new CLI on a throwaway vault: version, project, search, doctor."""
    env = dict(os.environ)
    for key in ("MEMTHENA_ROOT",):
        env.pop(key, None)
    env.update(MEMTHENA_SERVICE="0", MEMTHENA_UPDATE="0")
    with tempfile.TemporaryDirectory(prefix="memthena-update-check.") as tmp:
        vault, workspace = os.path.join(tmp, "vault"), os.path.join(tmp, "workspace")
        os.makedirs(workspace)
        steps = [
            ([cli, "--version"], lambda out: out.strip() == version),
            ([cli, "--root", vault, "project", "ensure", workspace, "--id", "proj_update_selfcheck"], lambda out: "project=ok" in out),
            ([cli, "--root", vault, "search", "proj_update_selfcheck", "selfcheck"], lambda out: True),
            ([cli, "doctor", vault], lambda out: "doctor=ok" in out),
        ]
        for argv, ok in steps:
            try:
                result = subprocess.run(argv, env=env, cwd=tmp, stdin=subprocess.DEVNULL, capture_output=True, timeout=120, check=False)
            except (OSError, subprocess.TimeoutExpired):
                return "%s did not run" % argv[-1]
            if result.returncode != 0 or not ok(result.stdout.decode("utf-8", "replace")):
                return "step `%s` failed" % " ".join(argv[1:3] if argv[1] != "--root" else argv[3:5])
    return ""


# ---------------------------------------------------------------------------
# Commands.

LAST_SAID = {}


def _say(**fields):
    LAST_SAID.clear()
    LAST_SAID.update(fields)
    print(" ".join("%s=%s" % (k, v) for k, v in fields.items()))


def cmd_check(args):
    reason = off_reason()
    if reason:
        _say(update="off", reason=reason, network="none")
        return 0
    require_keys()
    with update_lock(), tempfile.TemporaryDirectory(prefix="memthena-update.") as work:
        manifest = fetch_verified_manifest(work)
    current = args.cli_version
    latest = manifest["version"]
    install = "managed" if managed_version(args.package_root) else "unmanaged"
    skipped = latest in load_state().get("skip_versions", [])
    newer = _newer(latest, current)
    status = "available" if newer and not skipped else ("skipped" if newer else "none")
    _say(update=status, current=current, latest=latest, sequence=manifest["sequence"],
         expires=manifest["expires_at"], install=install)
    return 0


def _newer(latest, current):
    try:
        return version_key(latest) > version_key(current)
    except UpdateError:
        return True  # a dev build (e.g. 0.3.0-dev) is older than any release


def cmd_apply(args):
    reason = off_reason()
    if reason:
        _say(update="off", reason=reason, network="none")
        return 0
    if args.scheduled:
        jitter = int(os.environ.get("MEMTHENA_UPDATE_JITTER_SECONDS", DEFAULT_JITTER_SECONDS) or 0)
        if jitter > 0:
            time.sleep(__import__("random").SystemRandom().uniform(0, jitter))
        reason = off_reason()  # switched off while waiting
        if reason:
            _say(update="off", reason=reason, network="none")
            return 0
    current_version = managed_version(args.package_root)
    if not current_version:
        raise UpdateError(EXIT_DATA, "update apply only manages the per-user standalone install (~/.local/lib/llm-brain/<version>); "
                          "this copy is a checkout or a host plugin: update it through its host, or see `upgrade`")
    require_keys()
    with update_lock(), tempfile.TemporaryDirectory(prefix="memthena-update.", dir=_ensure(cache_dir())) as work:
        manifest = fetch_verified_manifest(work)
        latest = manifest["version"]
        state = load_state()
        if not _newer(latest, current_version):
            _say(update="none", current=current_version, latest=latest)
            return 0
        if latest in state.get("skip_versions", []):
            _say(update="skipped", current=current_version, latest=latest, reason="rolled-back-before")
            return 0
        artifact = next((a for a in manifest["artifacts"] if a["kind"] == "standalone"), None)
        if artifact is None:
            raise UpdateError(EXIT_NOINPUT, "manifest has no standalone artifact")
        archive = os.path.join(work, artifact["name"] + ".part")
        fetch(artifact["url"], archive, artifact["size"], "artifact")
        if os.path.getsize(archive) != artifact["size"] or _sha256(archive) != artifact["sha256"]:
            os.unlink(archive)
            log("apply", result="refused", reason="hash-mismatch", version=latest)
            raise UpdateError(EXIT_DATA, "artifact sha256/size does not match the signed manifest: nothing installed")
        root = install_root()
        old_dir = os.path.join(root, current_version)
        new_dir = os.path.join(root, latest)
        if os.path.exists(new_dir):
            raise UpdateError(EXIT_TEMPFAIL, "install folder for %s already exists; remove it or run `update rollback`" % latest)
        staging = tempfile.mkdtemp(prefix=".staging-", dir=root)
        try:
            tree = _safe_extract(archive, staging)
            with open(os.path.join(tree, "VERSION"), encoding="utf-8") as handle:
                if handle.read().strip() != latest:
                    raise UpdateError(EXIT_DATA, "artifact VERSION does not match the manifest")
            if not _cli_in(tree):
                raise UpdateError(EXIT_DATA, "artifact has no bin/memthena")
            os.rename(tree, new_dir)
        finally:
            shutil.rmtree(staging, ignore_errors=True)
        runtime = _prepare_runtime(new_dir, old_dir, latest, current_version)
        _point_launchers(new_dir)
        problem = post_install_check(_cli_in(new_dir), latest)
        if problem:
            _point_launchers(old_dir)
            shutil.rmtree(new_dir, ignore_errors=True)
            if runtime in ("copied", "built"):
                shutil.rmtree(_runtime_dir(latest), ignore_errors=True)
            state = load_state()
            state["skip_versions"] = sorted(set(state.get("skip_versions", [])) | {latest})
            save_state(state)
            log("apply", result="rolled-back", reason=problem.replace(" ", "-"), version=latest, kept=current_version)
            _say(update="rolled-back", current=current_version, failed=latest, reason="post-install-check")
            print("post-install check: %s; %s is still installed" % (problem, current_version), file=sys.stderr)
            return EXIT_SOFTWARE
        state = load_state()
        state.update(current=latest, previous=current_version)
        state["installed"] = sorted(set(state.get("installed", [])) | {latest}, key=version_key)
        _prune(state)
        save_state(state)
        log("apply", result="installed", version=latest, previous=current_version, sequence=manifest["sequence"], runtime=runtime)
        _say(update="installed", previous=current_version, current=latest, sequence=manifest["sequence"], rollback="memthena update rollback")
    _ensure_schedule_quietly()
    return 0


def _ensure_schedule_quietly():
    saved = dict(LAST_SAID)
    try:
        install_schedule()
    except (OSError, UpdateError, subprocess.SubprocessError) as err:
        print("memthena update: daily job not refreshed: %s" % err, file=sys.stderr)
    LAST_SAID.clear()
    LAST_SAID.update(saved)


def _ensure(path):
    os.makedirs(path, mode=0o700, exist_ok=True)
    return path


def _prune(state):
    """Keep current and previous.  Only folders this updater installed go."""
    keep = {state.get("current"), state.get("previous")}
    remaining = []
    for version in state.get("installed", []):
        if version in keep:
            remaining.append(version)
        else:
            shutil.rmtree(os.path.join(install_root(), version), ignore_errors=True)
    state["installed"] = remaining


def cmd_rollback(args):
    current_version = managed_version(args.package_root)
    if not current_version:
        raise UpdateError(EXIT_DATA, "update rollback only manages the per-user standalone install")
    with update_lock():
        state = load_state()
        previous = state.get("previous", "")
        prev_dir = os.path.join(install_root(), previous) if previous else ""
        if not previous or not _cli_in(prev_dir):
            raise UpdateError(EXIT_NOINPUT, "no previous version is kept, so there is nothing to roll back to")
        _point_launchers(prev_dir)
        check = subprocess.run([_cli_in(prev_dir), "--version"], capture_output=True, check=False,
                               env=dict(os.environ, MEMTHENA_SERVICE="0"))
        if check.returncode != 0 or check.stdout.decode().strip() != previous:
            _point_launchers(os.path.join(install_root(), current_version))
            raise UpdateError(EXIT_SOFTWARE, "previous version failed its check; %s stays installed" % current_version)
        state.update(current=previous, previous=current_version)
        skip = set(state.get("skip_versions", [])) | {current_version}
        skip.discard(previous)
        state["skip_versions"] = sorted(skip)
        save_state(state)
        log("rollback", version=previous, left=current_version)
        _say(update="rolled-back", current=previous, previous=current_version, auto_apply_skips=current_version)
    return 0


def cmd_switch(args, value):
    write_config_switch(value)
    _say(update=value, config=_tilde(config_file()),
         scheduled_run="makes-no-request" if value == "off" else "enabled")
    if value == "on" and managed_version(args.package_root):
        state = load_state()
        if state.pop("schedule_opt_out", None):
            save_state(state)
        _ensure_schedule_quietly()
    return 0


# ---------------------------------------------------------------------------
# Daily scheduled `update apply` (per user; never system-wide, never sudo).

SCHEDULE_LABEL = "com.memthena.update"
SCHEDULE_UNIT = "memthena-update"
CRON_MARKER = "# memthena-update"
DEFAULT_JITTER_SECONDS = 1800
SCHEDULE_PATH = "/usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin"


def _uid():
    return str(os.getuid())


def scheduler_kind():
    forced = os.environ.get("MEMTHENA_UPDATE_SCHEDULER", "")
    if forced:
        if forced not in ("launchd", "systemd", "cron", "none"):
            raise UpdateError(EXIT_USAGE, "MEMTHENA_UPDATE_SCHEDULER must be launchd, systemd, cron or none")
        return forced
    if sys.platform == "darwin":
        return "launchd" if shutil.which("launchctl") else "none"
    if shutil.which("systemctl"):
        probe = subprocess.run(["systemctl", "--user", "show-environment"], stdin=subprocess.DEVNULL,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)
        if probe.returncode == 0:
            return "systemd"
    return "cron" if shutil.which("crontab") else "none"


def _schedule_files(kind):
    if kind == "launchd":
        return [os.path.join(_home(), "Library", "LaunchAgents", SCHEDULE_LABEL + ".plist")]
    if kind == "systemd":
        base = os.path.join(os.environ.get("XDG_CONFIG_HOME") or os.path.join(_home(), ".config"), "systemd", "user")
        return [os.path.join(base, SCHEDULE_UNIT + ".service"), os.path.join(base, SCHEDULE_UNIT + ".timer")]
    return []


def _job_argv():
# >>> memthena-compat
    return [os.path.join(bin_dir(), "memthena"), "update", "apply", "--scheduled"]
# <<< memthena-compat


def _job_log():
    return os.path.join(state_dir(), "scheduled.log")


def render_schedule(kind, hour, minute):
    """Return {path: text} for file-based schedulers, or the crontab line."""
    argv = _job_argv()
    if kind == "launchd":
        import plistlib
        plist = {
            "Label": SCHEDULE_LABEL,
            "ProgramArguments": argv,
            "StartCalendarInterval": {"Hour": hour, "Minute": minute},
            "EnvironmentVariables": {"PATH": SCHEDULE_PATH},
            "StandardOutPath": _job_log(),
            "StandardErrorPath": _job_log(),
            "ProcessType": "Background",
            "LowPriorityIO": True,
            "RunAtLoad": False,
        }
        return {_schedule_files(kind)[0]: plistlib.dumps(plist).decode()}
    if kind == "systemd":
        service, timer = _schedule_files(kind)
        exec_start = " ".join('"%s"' % part if " " in part else part for part in argv)
        return {
            service: ("[Unit]\nDescription=Memthena daily signed update (memthena update apply)\n\n"
                      "[Service]\nType=oneshot\nEnvironment=MEMTHENA_UPDATE_JITTER_SECONDS=0\n"
                      "ExecStart=%s\nNice=10\n" % exec_start),
            timer: ("[Unit]\nDescription=Run Memthena's daily update check\n\n"
                    "[Timer]\nOnCalendar=*-*-* %02d:%02d:00\nRandomizedDelaySec=%d\nPersistent=true\n\n"
                    "[Install]\nWantedBy=timers.target\n" % (hour, minute, DEFAULT_JITTER_SECONDS)),
        }
    if kind == "cron":
        import shlex
        return "%d %d * * * %s >>%s 2>&1 %s" % (minute, hour, " ".join(shlex.quote(p) for p in argv),
                                                 shlex.quote(_job_log()), CRON_MARKER)
    return None


def _run_quiet(argv, stdin=None):
    return subprocess.run(argv, input=stdin, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)


def _crontab_lines():
    result = _run_quiet(["crontab", "-l"])
    text = result.stdout.decode("utf-8", "replace") if result.returncode == 0 else ""
    return [line for line in text.splitlines() if line.strip()]


def _activate(kind, changed):
    if kind == "launchd" and changed:
        path = _schedule_files(kind)[0]
        _run_quiet(["launchctl", "bootout", "gui/%s/%s" % (_uid(), SCHEDULE_LABEL)])
        result = _run_quiet(["launchctl", "bootstrap", "gui/" + _uid(), path])
        if result.returncode != 0:
            raise UpdateError(EXIT_UNAVAILABLE, "launchctl could not load the update job")
    elif kind == "systemd" and changed:
        _run_quiet(["systemctl", "--user", "daemon-reload"])
        result = _run_quiet(["systemctl", "--user", "enable", "--now", SCHEDULE_UNIT + ".timer"])
        if result.returncode != 0:
            raise UpdateError(EXIT_UNAVAILABLE, "systemctl --user could not enable the update timer")


def install_schedule(explicit=False):
    """Install or refresh the daily job.  Returns a status dict."""
    state = load_state()
    if state.get("schedule_opt_out") and not explicit:
        return {"schedule": "skipped", "reason": "removed-by-user"}
    if not trusted_keys():
        return {"schedule": "skipped", "reason": "no-release-key"}
    kind = scheduler_kind()
    if kind == "none":
        return {"schedule": "skipped", "reason": "no-user-scheduler"}
    if state.get("schedule_kind") not in (None, kind):
        remove_schedule(state.get("schedule_kind"))
    if "schedule_time" not in state:
        rng = __import__("random").SystemRandom()
        state["schedule_time"] = "%02d:%02d" % (rng.randrange(24), rng.randrange(60))
    hour, minute = (int(part) for part in state["schedule_time"].split(":"))
    rendered = render_schedule(kind, hour, minute)
    changed = False
    if kind == "cron":
        lines = _crontab_lines()
        kept = [line for line in lines if CRON_MARKER not in line]
        if kept + [rendered] != lines:
            text = "\n".join(kept + [rendered]) + "\n"
            if _run_quiet(["crontab", "-"], stdin=text.encode()).returncode != 0:
                raise UpdateError(EXIT_UNAVAILABLE, "crontab could not be updated")
            changed = True
    else:
        for path, text in rendered.items():
            try:
                with open(path, encoding="utf-8") as handle:
                    same = handle.read() == text
            except FileNotFoundError:
                same = False
            if not same:
                os.makedirs(os.path.dirname(path), exist_ok=True)
                _atomic_write(path, text.encode())
                os.chmod(path, 0o644)
                changed = True
        _activate(kind, changed)
    os.makedirs(state_dir(), mode=0o700, exist_ok=True)
    state = load_state()  # re-read: keep fields written meanwhile
    state.update(schedule_kind=kind, schedule_time="%02d:%02d" % (hour, minute))
    state.pop("schedule_opt_out", None)
    save_state(state)
    if changed:
        log("schedule", kind=kind, time="%02d:%02d" % (hour, minute))
    return {"schedule": "installed", "kind": kind, "time": "%02d:%02d" % (hour, minute), "changed": "yes" if changed else "no"}


def remove_schedule(kind):
    if kind == "launchd":
        _run_quiet(["launchctl", "bootout", "gui/%s/%s" % (_uid(), SCHEDULE_LABEL)])
    elif kind == "systemd":
        _run_quiet(["systemctl", "--user", "disable", "--now", SCHEDULE_UNIT + ".timer"])
    elif kind == "cron" and shutil.which("crontab"):
        lines = _crontab_lines()
        kept = [line for line in lines if CRON_MARKER not in line]
        if kept != lines:
            _run_quiet(["crontab", "-"], stdin=(("\n".join(kept) + "\n") if kept else "").encode())
    for path in _schedule_files(kind):
        with contextlib.suppress(FileNotFoundError):
            os.unlink(path)
    if kind == "systemd":
        _run_quiet(["systemctl", "--user", "daemon-reload"])


def cmd_schedule(args):
    if not managed_version(args.package_root):
        raise UpdateError(EXIT_DATA, "the daily update job is only for the per-user standalone install (~/.local/lib/llm-brain/<version>)")
    _say(**install_schedule(explicit=True))
    return 0


def cmd_schedule_auto(args):
    """From the install/upgrade path: like `schedule`, but respects `unschedule`."""
    if managed_version(args.package_root):
        _say(**install_schedule(explicit=False))
    else:
        _say(schedule="skipped", reason="not-a-per-user-install")
    return 0


def cmd_unschedule(args):
    state = load_state()
    kind = state.get("schedule_kind") or scheduler_kind()
    remove_schedule(kind)
    state = load_state()
    state.pop("schedule_kind", None)
    state["schedule_opt_out"] = True
    save_state(state)
    log("unschedule", kind=kind)
    _say(schedule="removed", kind=kind)
    return 0


def _tilde(path):
    home = _home().rstrip("/")
    return "~" + path[len(home):] if path.startswith(home + "/") else path


def cmd_status(args):
    state = load_state()
    reason = off_reason()
    _say(update="off" if reason else "on", **({"reason": reason} if reason else {}))
    kind = state.get("schedule_kind", "")
    files = _schedule_files(kind) if kind else []
    if not kind:
        _say(schedule="none", reason="removed-by-user" if state.get("schedule_opt_out") else "not-installed")
    else:
        present = all(os.path.exists(path) for path in files) if files else any(CRON_MARKER in line for line in _crontab_lines()) if shutil.which("crontab") else False
        _say(schedule=kind, time=state.get("schedule_time", "-") + "-local", jitter="%dm" % (DEFAULT_JITTER_SECONDS // 60),
             installed="yes" if present else "missing", where=",".join(_tilde(p) for p in files) or "crontab")
        if reason:
            _say(scheduled_run="runs-daily-but-makes-no-request", until="memthena update on")
    _say(last_check=state.get("last_check", "never"), last_sequence=state.get("last_sequence", "-"))
    _say(last_result=state.get("last_result", "none-yet"), action=state.get("last_action", "-"), at=state.get("last_result_at", "-"),
         detail=state.get("last_result_detail", "-"))
    _say(current=managed_version(args.package_root) or args.cli_version,
         install="managed" if managed_version(args.package_root) else "unmanaged", previous=state.get("previous", "-"))
    return 0


def record_result(action, result, detail=""):
    try:
        state = load_state()
        state.update(last_action=action, last_result=result, last_result_at=_now().strftime("%Y-%m-%dT%H:%M:%SZ"),
                     last_result_detail=(re.sub(r"\s+", "-", detail.strip())[:160] or "-"))
        save_state(state)
    except (OSError, UpdateError):
        pass


# Publisher-side helpers (run by the release script, not by end users).

def cmd_make_manifest(argv):
    import argparse
    parser = argparse.ArgumentParser(prog="self_update.py make-manifest")
    parser.add_argument("--version", required=True)
    parser.add_argument("--sequence", type=int, required=True)
    parser.add_argument("--base-url", required=True)
    parser.add_argument("--valid-days", type=int, default=60)
    parser.add_argument("--notes-file")
    parser.add_argument("--artifact", action="append", default=[], help="KIND=PATH")
    opts = parser.parse_args(argv)
    version_key(opts.version)
    now = _now().replace(microsecond=0)
    manifest = {"format": FORMAT, "channel": CHANNEL, "sequence": opts.sequence, "version": opts.version,
                "published_at": now.strftime("%Y-%m-%dT%H:%M:%SZ"),
                "expires_at": (now + dt.timedelta(days=opts.valid_days)).strftime("%Y-%m-%dT%H:%M:%SZ"), "artifacts": []}
    for spec in opts.artifact:
        kind, _, path = spec.partition("=")
        name = os.path.basename(path)
        manifest["artifacts"].append({"kind": kind, "name": name, "url": "%s/stable/%s/%s" % (opts.base_url.rstrip("/"), opts.version, name),
                                      "sha256": _sha256(path), "size": os.path.getsize(path)})
    if opts.notes_file:
        with open(opts.notes_file, encoding="utf-8") as handle:
            manifest["notes"] = handle.read().strip()
    raw = (json.dumps(manifest, indent=2, sort_keys=True) + "\n").encode()
    validate_manifest(raw, now)
    sys.stdout.write(raw.decode())
    return 0


def cmd_verify_files(argv):
    """Offline verify a manifest + .minisig (+ artifacts in a folder)."""
    import argparse
    parser = argparse.ArgumentParser(prog="self_update.py verify-files")
    parser.add_argument("--manifest", required=True)
    parser.add_argument("--artifacts-dir")
    opts = parser.parse_args(argv)
    keys = trusted_keys()
    if not keys:
        raise UpdateError(EXIT_UNAVAILABLE, "no pinned release key (set MEMTHENA_UPDATE_PUBKEY to the .pub file to check a new key)")
    with open(opts.manifest, "rb") as handle:
        raw = handle.read()
    with open(opts.manifest + ".minisig", encoding="utf-8") as handle:
        minisign_verify(raw, handle.read(), keys)
    manifest = validate_manifest(raw, _now())
    if opts.artifacts_dir:
        for item in manifest["artifacts"]:
            path = os.path.join(opts.artifacts_dir, item["name"])
            if _sha256(path) != item["sha256"] or os.path.getsize(path) != item["size"]:
                raise UpdateError(EXIT_DATA, "artifact %s does not match the manifest" % item["name"])
    _say(verify="ok", version=manifest["version"], sequence=manifest["sequence"], expires=manifest["expires_at"])
    return 0


def main(argv):
    import argparse
    if argv and argv[0] in ("make-manifest", "verify-files"):
        try:
            return (cmd_make_manifest if argv[0] == "make-manifest" else cmd_verify_files)(argv[1:])
        except UpdateError as err:
            print("memthena update: %s" % err, file=sys.stderr)
            return err.code
    parser = argparse.ArgumentParser(prog="memthena update", add_help=False)
    parser.add_argument("--cli-version", required=True)
    parser.add_argument("--package-root", required=True)
    parser.add_argument("action", nargs="?", default="check")
    parser.add_argument("--scheduled", action="store_true")
    args, extra = parser.parse_known_args(argv)
    if extra or (args.scheduled and args.action != "apply"):
        print("memthena update: unexpected arguments: %s" % " ".join(extra or ["--scheduled"]), file=sys.stderr)
        return EXIT_USAGE
    actions = {"check": cmd_check, "apply": cmd_apply, "rollback": cmd_rollback, "status": cmd_status,
               "schedule": cmd_schedule, "unschedule": cmd_unschedule, "schedule-auto": cmd_schedule_auto,
               "off": lambda a: cmd_switch(a, "off"), "on": lambda a: cmd_switch(a, "on")}
    if args.action not in actions:
        print("memthena update: use check, apply, rollback, status, off, on, schedule or unschedule", file=sys.stderr)
        return EXIT_USAGE
    recorded = args.action in ("check", "apply", "rollback")
    label = args.action + (" (scheduled)" if args.scheduled else "")
    try:
        code = actions[args.action](args)
        if recorded:
            record_result(label.replace(" ", "-").replace("(", "").replace(")", ""), LAST_SAID.get("update", "ok"))
        return code
    except UpdateError as err:
        print("memthena update: %s" % err, file=sys.stderr)
        if recorded:
            record_result(label.replace(" ", "-").replace("(", "").replace(")", ""), "error", str(err))
        return err.code


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
