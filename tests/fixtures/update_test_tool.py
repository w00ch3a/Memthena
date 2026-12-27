#!/usr/bin/env python3
"""Test-only helpers for tests/self-update-self-check.sh.

keygen DIR            throwaway Ed25519 key (DIR/key.seed, DIR/key.pub); tests only
sign KEYDIR FILE      write FILE.minisig in minisign format
minisign ...          stand-in for `minisign -S -s KEYDIR -m FILE -t COMMENT`
serve DIR PORTFILE LOG  127.0.0.1 static server that logs every request's headers
"""
import base64
import hashlib
import http.server
import json
import os
import sys

# Ed25519 (RFC 8032) and minisign, copied from the former lib/self_update.py
# so this fixture can still sign after that helper moved into memthena-core.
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


def minisign_sign(message: bytes, seed: bytes, key_id: bytes, trusted_comment: str) -> str:
    """Write a prehashed (ED) minisign signature.  Test signer only."""
    sig = ed25519_sign(seed, hashlib.blake2b(message, digest_size=64).digest())
    trusted = trusted_comment.encode("utf-8")
    global_sig = ed25519_sign(seed, sig + trusted)
    return "untrusted comment: signature from memthena test key\n%s\ntrusted comment: %s\n%s\n" % (
        base64.b64encode(b"ED" + key_id + sig).decode(), trusted_comment, base64.b64encode(global_sig).decode())


def keygen(directory):
    os.makedirs(directory, exist_ok=True)
    seed, key_id = os.urandom(32), os.urandom(8)
    with open(os.path.join(directory, "key.seed"), "w") as handle:
        handle.write(seed.hex() + "\n" + key_id.hex() + "\n")
    with open(os.path.join(directory, "key.pub"), "w") as handle:
        handle.write("untrusted comment: memthena TEST key (never for releases)\n")
        handle.write(base64.b64encode(b"Ed" + key_id + ed25519_public(seed)).decode() + "\n")


def sign(directory, path, comment="memthena-update test"):
    with open(os.path.join(directory, "key.seed")) as handle:
        seed_hex, key_hex = handle.read().split()
    with open(path, "rb") as handle:
        data = handle.read()
    with open(path + ".minisig", "w") as handle:
        handle.write(minisign_sign(data, bytes.fromhex(seed_hex), bytes.fromhex(key_hex), comment))


class Handler(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        with open(self.server.request_log, "a") as handle:
            handle.write(json.dumps({"method": self.command, "path": self.path, "headers": [[k, v] for k, v in self.headers.items()]}) + "\n")
        return super().do_GET()


def serve(directory, port_file, request_log):
    os.chdir(directory)
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.request_log = request_log
    with open(port_file + ".tmp", "w") as handle:
        handle.write(str(server.server_address[1]))
    os.replace(port_file + ".tmp", port_file)
    server.serve_forever()


def main(argv):
    command = argv[0]
    if command == "keygen":
        keygen(argv[1])
    elif command == "sign":
        sign(argv[1], argv[2], *argv[3:4])
    elif command == "minisign":
        opts = dict(zip(argv[2::2], argv[3::2])) if argv[1] == "-S" else {}
        sign(opts["-s"], opts["-m"], opts.get("-t", "memthena-update test"))
    elif command == "serve":
        serve(argv[1], argv[2], argv[3])
    else:
        raise SystemExit("unknown command")


if __name__ == "__main__":
    main(sys.argv[1:])
