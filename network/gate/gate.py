"""Narrow Ollama HTTP gate over a Unix socket. Standard library only.

Never logs request contents. Upstream is loopback only; requests are rebuilt
instead of forwarding untrusted HTTP headers or a second pipelined request.
"""

import argparse
import asyncio
import json
import os
import re
import signal
import sys

MAX_BODY = 8 * 1024 * 1024
MAX_HEADERS = 64 * 1024
HEADER_NAME = re.compile(rb"[!#$%&'*+.^_`|~0-9A-Za-z-]+")


def _model_name(value):
    if not isinstance(value, str) or not value:
        return None
    return value if ":" in value.rsplit("/", 1)[-1] else value + ":latest"


def _unique_object(pairs):
    value = {}
    for key, item in pairs:
        if key in value:
            raise ValueError("duplicate JSON key")
        value[key] = item
    return value


def _canonical_body(path, body, model):
    """One unambiguous selector, independent of upstream JSON case folding."""
    try:
        value = json.loads(body, object_pairs_hook=_unique_object)
        if not isinstance(value, dict):
            return None
        if any(key.casefold() in ("model", "name") and key not in ("model", "name")
               for key in value):
            return None
        names = [value[key] for key in ("model", "name") if key in value]
        if path == "/v1/chat/completions" and "model" not in value:
            return None
        if not names or any(_model_name(name) != _model_name(model) for name in names):
            return None
        value.pop("name", None)
        value["model"] = model
        encoded = json.dumps(value, separators=(",", ":"), ensure_ascii=False,
                             allow_nan=False).encode("utf-8")
        return encoded if len(encoded) <= MAX_BODY else None
    except (ValueError, UnicodeError, RecursionError):
        return None


def decide(method, path, body, model):
    """Return (allowed, bounded printable evidence key), without side effects."""
    key = f"{method} {path}"
    if len(key) > 253 or any(ord(c) < 33 or ord(c) > 126 for c in method + path):
        return False, "(invalid)"
    if len(body) > MAX_BODY:
        return False, key
    if method == "GET" and path in ("/api/version", "/api/tags", "/v1/models"):
        return not body, key
    if method != "POST" or path not in ("/api/show", "/v1/chat/completions"):
        return False, key
    return _canonical_body(path, body, model) is not None, key


class Gate:
    def __init__(self, model, upstream):
        self.model = model
        self.upstream = upstream
        self.summary = {"allowed": {}, "refused": {}}
        self.tasks = set()

    def count(self, allowed, key):
        counts = self.summary["allowed" if allowed else "refused"]
        if key not in counts and len(counts) >= 99:
            key = "(other)"
        counts[key] = counts.get(key, 0) + 1

    async def handle(self, reader, writer):
        task = asyncio.current_task()
        self.tasks.add(task)
        upstream_writer = None
        key = "(invalid)"
        counted = False
        try:
            if len(self.tasks) > 64:
                raise ValueError("connection limit")
            async with asyncio.timeout(10):
                head = await reader.readuntil(b"\r\n\r\n")
                if len(head) > MAX_HEADERS:
                    raise ValueError("header limit")
                request, *lines = head[:-4].split(b"\r\n")
                method, path, version = request.decode("ascii").split(" ")
                _, key = decide(method, path, b"", self.model)
                if version not in ("HTTP/1.0", "HTTP/1.1"):
                    raise ValueError("version")
                headers = {}
                for line in lines:
                    name, sep, value = line.partition(b":")
                    name = name.lower()
                    if not sep or not HEADER_NAME.fullmatch(name) or name in headers:
                        raise ValueError("ambiguous headers")
                    if any(c < 32 and c != 9 or c == 127 for c in value):
                        raise ValueError("invalid header")
                    headers[name] = value.strip()
                length = headers.get(b"content-length", b"0")
                if b"transfer-encoding" in headers or not re.fullmatch(rb"[0-9]{1,10}", length):
                    raise ValueError("framing")
                length = int(length)
                if length > MAX_BODY:
                    raise ValueError("body limit")
                body = await reader.readexactly(length)
                allowed, key = decide(method, path, body, self.model)
                if not allowed:
                    raise ValueError("policy")
                if method == "POST":
                    body = _canonical_body(path, body, self.model)
                    if body is None:
                        raise ValueError("policy")
            self.count(True, key)
            counted = True
            async with asyncio.timeout(10):
                upstream_reader, upstream_writer = await asyncio.open_connection(*self.upstream)
                upstream_writer.write(
                    f"{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n"
                    f"Content-Length: {len(body)}\r\nContent-Type: application/json\r\n"
                    "Connection: close\r\n\r\n".encode("ascii") + body
                )
                await upstream_writer.drain()
            while True:
                async with asyncio.timeout(120):
                    chunk = await upstream_reader.read(65536)
                    if not chunk:
                        break
                    writer.write(chunk)
                    await writer.drain()
        except (ValueError, UnicodeError, asyncio.IncompleteReadError,
                asyncio.LimitOverrunError, TimeoutError, OSError):
            if not counted:
                self.count(False, key)
                writer.write(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                try:
                    await writer.drain()
                except OSError:
                    pass
        finally:
            if upstream_writer is not None:
                upstream_writer.close()
            writer.close()
            self.tasks.discard(task)


async def serve(args):
    gate = Gate(args.model, ("127.0.0.1", args.upstream))
    stop = asyncio.Event()
    loop = asyncio.get_running_loop()
    for sig in (signal.SIGTERM, signal.SIGINT):
        loop.add_signal_handler(sig, stop.set)
    server = await asyncio.start_unix_server(gate.handle, args.socket, limit=MAX_HEADERS)
    os.chmod(args.socket, 0o660)
    print("CTXY-GATE-READY", file=sys.stderr, flush=True)
    try:
        await stop.wait()
    finally:
        server.close()
        await server.wait_closed()
        tasks = list(gate.tasks)
        for task in tasks:
            task.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)
        print("CTXY-GATE-SUMMARY " + json.dumps(gate.summary, sort_keys=True), flush=True)


def loopback_port(value):
    host, sep, port = value.rpartition(":")
    if host != "127.0.0.1" or not sep or not port.isascii() or not port.isdigit():
        raise argparse.ArgumentTypeError("upstream must be 127.0.0.1:<port>")
    if not 1 <= int(port) <= 65535:
        raise argparse.ArgumentTypeError("invalid port")
    return int(port)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--socket", required=True)
    parser.add_argument("--model", required=True)
    parser.add_argument("--upstream", type=loopback_port, default="127.0.0.1:11434")
    asyncio.run(serve(parser.parse_args()))
