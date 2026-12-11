#!/usr/bin/env python3
"""Tiny OpenAI-compatible stub server for the 0.17 local-model self-checks.

usage: openai_stub.py STATE_DIR
Binds 127.0.0.1 on a random port and writes it to STATE_DIR/port.  Per request
it reads STATE_DIR/reply.txt (the chat completion message content) and
STATE_DIR/dims (embedding dimensions, default 8), and appends each request
body to STATE_DIR/requests.jsonl.  Standard library only; test use only.
"""
import hashlib
import http.server
import json
import math
import sys
import threading
from pathlib import Path

state = Path(sys.argv[1])
lock = threading.Lock()


def read(name, default=""):
    try:
        return (state / name).read_text(encoding="utf-8")
    except OSError:
        return default


def vector(text, dims):
    values = []
    for index in range(dims):
        digest = hashlib.sha256(f"{index}|{text.lower()}".encode()).digest()
        values.append(int.from_bytes(digest[:4], "big") / 2**32 - 0.5)
    for word in text.lower().split():
        slot = int(hashlib.sha256(word.encode()).hexdigest(), 16) % dims
        values[slot] += 1.0
    norm = math.sqrt(sum(v * v for v in values)) or 1.0
    return [v / norm for v in values]


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def send(self, code, body):
        data = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.path.endswith("/models"):
            self.send(200, {"object": "list", "data": [{"id": "nomic-embed-text:latest", "object": "model"}, {"id": "stub-model", "object": "model"}]})
        else:
            self.send(404, {"error": "not found"})

    def do_POST(self):
        length = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(length)
        try:
            body = json.loads(raw)
        except ValueError:
            self.send(400, {"error": "bad json"})
            return
        with lock, open(state / "requests.jsonl", "a", encoding="utf-8") as log:
            log.write(json.dumps({"path": self.path, "bytes": len(raw), "auth": bool(self.headers.get("Authorization")), "body": body}) + "\n")
        if self.path.endswith("/chat/completions"):
            self.send(200, {"id": "stub", "object": "chat.completion", "model": body.get("model"),
                            "choices": [{"index": 0, "message": {"role": "assistant", "content": read("reply.txt", '{"candidates": []}')}, "finish_reason": "stop"}]})
        elif self.path.endswith("/embeddings"):
            dims = int(read("dims", "8").strip() or 8)
            inputs = body.get("input")
            inputs = [inputs] if isinstance(inputs, str) else list(inputs or [])
            self.send(200, {"object": "list", "model": body.get("model"),
                            "data": [{"object": "embedding", "index": i, "embedding": vector(t, dims)} for i, t in enumerate(inputs)]})
        else:
            self.send(404, {"error": "not found"})


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
(state / "port.tmp").write_text(str(server.server_address[1]))
(state / "port.tmp").replace(state / "port")
server.serve_forever()
