#!/usr/bin/env python3
"""Test-only helpers for tests/self-update-self-check.sh.

keygen DIR            throwaway Ed25519 key (DIR/key.seed, DIR/key.pub); tests only
sign KEYDIR FILE      write FILE.minisig in minisign format
minisign ...          stand-in for `minisign -S -s KEYDIR -m FILE -t COMMENT`
serve DIR PORTFILE LOG  127.0.0.1 static server that logs every request's headers
"""
import base64
import http.server
import json
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "lib"))
import self_update as su  # noqa: E402


def keygen(directory):
    os.makedirs(directory, exist_ok=True)
    seed, key_id = os.urandom(32), os.urandom(8)
    with open(os.path.join(directory, "key.seed"), "w") as handle:
        handle.write(seed.hex() + "\n" + key_id.hex() + "\n")
    with open(os.path.join(directory, "key.pub"), "w") as handle:
        handle.write("untrusted comment: memthena TEST key (never for releases)\n")
        handle.write(base64.b64encode(b"Ed" + key_id + su.ed25519_public(seed)).decode() + "\n")


def sign(directory, path, comment="memthena-update test"):
    with open(os.path.join(directory, "key.seed")) as handle:
        seed_hex, key_hex = handle.read().split()
    with open(path, "rb") as handle:
        data = handle.read()
    with open(path + ".minisig", "w") as handle:
        handle.write(su.minisign_sign(data, bytes.fromhex(seed_hex), bytes.fromhex(key_hex), comment))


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
