"""Tests for the shipped model gate. Loopback and a temporary socket only."""
import asyncio
import json
import os
import signal
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))

import gate  # noqa: E402

MODEL = "llama3.1:8b"


def chat(model=MODEL):
    return json.dumps({"model": model, "messages": [{"role": "user", "content": "hi"}]}).encode()


class Decide(unittest.TestCase):
    def test_allow_list_paths_and_methods(self):
        for method, path, body in [
            ("GET", "/api/version", b""),
            ("GET", "/api/tags", b""),
            ("GET", "/v1/models", b""),
            ("POST", "/api/show", json.dumps({"model": MODEL}).encode()),
            ("POST", "/api/show", json.dumps({"name": MODEL}).encode()),
            ("POST", "/v1/chat/completions", chat()),
        ]:
            self.assertEqual(gate.decide(method, path, body, MODEL), (True, f"{method} {path}"), path)
        for method, path in [("GET", "/v1/chat/completions"), ("POST", "/api/tags"), ("DELETE", "/api/tags")]:
            allowed, _ = gate.decide(method, path, chat(), MODEL)
            self.assertFalse(allowed, f"{method} {path}")

    def test_model_changing_and_downloading_paths_are_refused(self):
        for path in ["/api/pull", "/api/delete", "/api/create", "/api/copy", "/api/push",
                     "/api/embed", "/api/generate", "/api/chat", "/api/blobs/sha256:00"]:
            for method in ("POST", "DELETE", "GET", "HEAD"):
                allowed, key = gate.decide(method, path, chat(), MODEL)
                self.assertFalse(allowed, f"{method} {path}")
                self.assertEqual(key, f"{method} {path}")

    def test_chat_and_show_need_the_run_model(self):
        for body in [chat("qwen2.5:7b-instruct"), json.dumps({"messages": []}).encode(),
                     b"not json", b"[1, 2]", json.dumps({"model": 5}).encode(), b""]:
            self.assertFalse(gate.decide("POST", "/v1/chat/completions", body, MODEL)[0], body)
            self.assertFalse(gate.decide("POST", "/api/show", body, MODEL)[0], body)

    def test_an_implicit_latest_tag_is_the_same_model(self):
        self.assertTrue(gate.decide("POST", "/v1/chat/completions", chat("qwen-security"), "qwen-security:latest")[0])
        self.assertTrue(gate.decide("POST", "/v1/chat/completions", chat("qwen-security:latest"), "qwen-security")[0])
        self.assertFalse(gate.decide("POST", "/v1/chat/completions", chat("qwen-security:32k"), "qwen-security")[0])

    def test_ambiguous_model_selectors_are_refused(self):
        for body in [
            b'{"model":"llama3.1:8b","Model":"other:latest"}',
            b'{"Model":"other:latest","model":"llama3.1:8b"}',
            b'{"model":"other:latest","model":"llama3.1:8b"}',
            b'{"model":"llama3.1:8b","model":"other:latest"}',
            b'{"model":"llama3.1:8b","NAME":"other:latest"}',
            b'{"name":"llama3.1:8b","Name":"other:latest"}',
            br'{"model":"llama3.1:8b","\u004dodel":"other:latest"}',
            br'{"\u006dodel":"other:latest","model":"llama3.1:8b"}',
        ]:
            for path in ("/api/show", "/v1/chat/completions"):
                with self.subTest(body=body, path=path):
                    self.assertFalse(gate.decide("POST", path, body, MODEL)[0])

    def test_query_strings_and_path_tricks_are_refused(self):
        for path in ["/v1/chat/completions?x=1", "/v1/../api/pull", "//api/tags", "/api/%74ags",
                     "/api/tags/", "/API/TAGS", "http://127.0.0.1:11434/api/tags", "*"]:
            self.assertFalse(gate.decide("GET", path, b"", MODEL)[0], path)
            self.assertFalse(gate.decide("POST", path, chat(), MODEL)[0], path)
        self.assertEqual(gate.decide("GET", "/\x00bad", b"", MODEL), (False, "(invalid)"))
        self.assertEqual(gate.decide("GET", "/" + "a" * 300, b"", MODEL), (False, "(invalid)"))
        self.assertEqual(gate.decide("GET", "/" + "a" * 249, b"", MODEL), (False, "(invalid)"))


class FakeUpstream:
    """Counts requests by path and answers with a streamed reply."""

    def __init__(self):
        self.paths = []
        self.bodies = []

    async def start(self):
        self.server = await asyncio.start_server(self.handle, "127.0.0.1", 0)
        self.port = self.server.sockets[0].getsockname()[1]

    async def handle(self, reader, writer):
        try:
            head = await reader.readuntil(b"\r\n\r\n")
            line = head.split(b"\r\n", 1)[0].decode()
            self.paths.append(line.split(" ")[1])
            length = 0
            for header in head.split(b"\r\n")[1:]:
                if header.lower().startswith(b"content-length:"):
                    length = int(header.split(b":", 1)[1])
            self.bodies.append(await reader.readexactly(length))
            for part in self.reply_parts:
                writer.write(part)
                await writer.drain()
                await asyncio.sleep(0)
        finally:
            writer.close()
            await writer.wait_closed()

    reply_parts = [
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n",
        b"5\r\nhello\r\n", b"6\r\n world\r\n", b"0\r\n\r\n",
    ]


class Transport(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.temp = tempfile.TemporaryDirectory(dir=os.getcwd())
        self.socket = os.path.join(self.temp.name, "ollama.sock")
        self.upstream = FakeUpstream()
        await self.upstream.start()
        self.process = await asyncio.create_subprocess_exec(
            sys.executable, "-B", "-I", os.path.join(os.path.dirname(__file__), "..", "gate.py"),
            "--socket", self.socket, "--model", MODEL,
            "--upstream", f"127.0.0.1:{self.upstream.port}",
            stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE,
        )
        ready = await asyncio.wait_for(self.process.stderr.readline(), 5)
        self.assertEqual(ready, b"CTXY-GATE-READY\n")

    async def asyncTearDown(self):
        if self.process.returncode is None:
            self.process.terminate()
        await asyncio.wait_for(self.process.communicate(), 5)
        self.upstream.server.close()
        await self.upstream.server.wait_closed()
        self.temp.cleanup()

    async def request(self, method="POST", path="/v1/chat/completions", body=None,
                      headers=b"", length=None):
        if body is None:
            body = chat()
        reader, writer = await asyncio.open_unix_connection(self.socket)
        writer.write(
            f"{method} {path} HTTP/1.1\r\nHost: untrusted\r\nContent-Length: {len(body) if length is None else length}\r\n".encode()
            + headers + b"\r\n" + body
        )
        await writer.drain()
        reply = await asyncio.wait_for(reader.read(), 5)
        writer.close()
        await writer.wait_closed()
        return reply

    async def test_forwards_allowed_requests_and_streams_the_reply(self):
        self.assertEqual(await self.request(), b"".join(FakeUpstream.reply_parts))
        self.assertEqual(self.upstream.paths, ["/v1/chat/completions"])

    async def test_refused_requests_never_reach_upstream(self):
        for path in ("/api/pull", "/api/delete", "/api/create", "/api/copy", "/api/push"):
            self.assertIn(b" 403 ", await self.request(path=path))
        self.assertIn(b" 403 ", await self.request(body=chat("other")))
        self.assertEqual(self.upstream.paths, [])

    async def test_ambiguous_selectors_never_reach_upstream(self):
        for body in [
            b'{"model":"llama3.1:8b","Model":"other:latest"}',
            b'{"Model":"other:latest","model":"llama3.1:8b"}',
            br'{"\u006dodel":"other:latest","model":"llama3.1:8b"}',
        ]:
            self.assertIn(b" 403 ", await self.request(body=body))
        self.assertEqual(self.upstream.paths, [])

    async def test_forwarded_model_selector_is_canonical_and_fixed(self):
        body = br'{ "\u006eame" : "llama3.1:8b", "verbose": false }'
        self.assertIn(b" 200 ", await self.request(path="/api/show", body=body))
        self.assertEqual(self.upstream.bodies, [b'{"verbose":false,"model":"llama3.1:8b"}'])

    async def test_oversized_body_is_refused_without_forwarding(self):
        self.assertIn(b" 403 ", await self.request(body=b"", length=8 * 1024 * 1024 + 1))
        self.assertEqual(self.upstream.paths, [])

    async def test_ambiguous_framing_is_refused_without_forwarding(self):
        for header in (b"Content-Length: 0\r\n", b"Transfer-Encoding: chunked\r\n",
                       b"Bad Header: value\r\n", b" folded: value\r\n"):
            self.assertIn(b" 403 ", await self.request(headers=header))
        self.assertEqual(self.upstream.paths, [])

    async def test_sigterm_prints_one_summary_line(self):
        await self.request()
        await self.request(path="/api/pull")
        self.process.send_signal(signal.SIGTERM)
        out, err = await asyncio.wait_for(self.process.communicate(), 5)
        self.assertEqual(self.process.returncode, 0, err)
        lines = out.decode().splitlines()
        self.assertEqual(len(lines), 1)
        self.assertTrue(lines[0].startswith("CTXY-GATE-SUMMARY "))
        self.assertEqual(json.loads(lines[0].split(" ", 1)[1]), {
            "allowed": {"POST /v1/chat/completions": 1},
            "refused": {"POST /api/pull": 1},
        })


if __name__ == "__main__":
    unittest.main()
