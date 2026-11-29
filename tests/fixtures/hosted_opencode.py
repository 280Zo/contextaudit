#!/usr/bin/python3
import base64
import json
import os
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

root = Path(os.environ["CTXY_HOSTED_FIXTURE"])
if sys.argv[1:] == ["debug", "paths", "config"]:
    print(root)
    sys.exit(0)
assert sys.argv[1:] == ["serve", "--stdio", "--hostname", "127.0.0.1", "--port", "0"]
password = os.environ["OPENCODE_PASSWORD"]
expected = "Basic " + base64.b64encode(f"opencode:{password}".encode()).decode()


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def authorized(self):
        if self.headers.get("Authorization") == expected:
            return True
        self.send_error(401)
        return False

    def reply(self, value, *, chunked=False):
        data = json.dumps(value).encode()
        self.send_response(200)
        if chunked:
            self.send_header("Transfer-Encoding", "chunked")
            self.send_header("Trailer", "X-Fixture")
        else:
            self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        if chunked:
            self.wfile.write(f"{len(data):x};fixture=yes\r\n".encode())
            self.wfile.write(data + b"\r\n0\r\nX-Fixture: yes\r\n\r\n")
        else:
            self.wfile.write(data)

    def do_GET(self):
        if self.authorized():
            assert self.path.startswith("/api/model?location%5Bdirectory%5D=")
            self.reply({"data": [{"providerID": "fixture", "id": "model", "enabled": True}]})

    def do_POST(self):
        if self.authorized():
            assert self.path == "/api/experimental/generate/text"
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            assert set(body) == {"prompt", "model"}
            assert body["model"] == {"providerID": "fixture", "id": "model"}
            with (root / "requests.jsonl").open("a") as log:
                log.write(json.dumps(body) + "\n")
            if os.environ.get("CTXY_PAUSE_BASELINE") == "1" and "BASELINE_SENTINEL" in body["prompt"]:
                (root / "baseline-paused").touch()
                threading.Event().wait(45)
                return
            self.reply({"data": {"text": "```python\npass\n```"}}, chunked=True)

    def log_message(self, *_):
        pass


with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
    print(json.dumps({"url": f"http://127.0.0.1:{server.server_port}"}), flush=True)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    sys.stdin.read()
    server.shutdown()
(root / "host-closed").touch()
