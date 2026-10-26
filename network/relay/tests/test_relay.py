"""Tests for the shipped allow-list relay. Loopback sockets only; no network."""
import asyncio
import json
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))

import relay  # noqa: E402

ALLOW = frozenset({"allowed.test"})


class PureFunctions(unittest.TestCase):
    def test_normalize_host_rejects_ip_literal_userinfo_and_bad_characters(self):
        for raw in ["1.2.3.4", "[::1]", "a@b.test", "api.anthropic.com@evil.test", "", "a b", "a_b.test", "x" * 254]:
            self.assertIsNone(relay.normalize_host(raw), raw)
        self.assertEqual(relay.normalize_host("API.Anthropic.COM."), "api.anthropic.com")

    def test_forbidden_addresses(self):
        for ip in ["127.0.0.1", "10.0.0.5", "169.254.1.1", "192.168.1.1", "172.16.0.1", "::1", "fe80::1", "fc00::1", "0.0.0.0", "::ffff:127.0.0.1", "224.0.0.1"]:
            self.assertTrue(relay.is_forbidden_address(ip), ip)
        for ip in ["8.8.8.8", "2606:4700::1111"]:
            self.assertFalse(relay.is_forbidden_address(ip), ip)
        self.assertTrue(relay.is_forbidden_address("not-an-ip"))

    def test_decide_allows_only_connect_to_listed_host_on_443(self):
        self.assertEqual(relay.decide("CONNECT", "allowed.test:443", ALLOW), (True, "allowed.test"))
        self.assertEqual(relay.decide("CONNECT", "ALLOWED.test.:443", ALLOW), (True, "allowed.test"))
        for target in ["allowed.test:80", "allowed.test:8443", "allowed.test", "allowed.test:"]:
            allowed, name = relay.decide("CONNECT", target, ALLOW)
            self.assertFalse(allowed, target)
        self.assertEqual(relay.decide("GET", "http://allowed.test/", ALLOW), (False, "(not-connect)"))
        self.assertEqual(relay.decide("CONNECT", "other.test:443", ALLOW), (False, "other.test"))
        self.assertEqual(relay.decide("CONNECT", "1.2.3.4:443", ALLOW), (False, "(invalid)"))
        self.assertEqual(relay.decide("CONNECT", "allowed.test@evil.test:443", ALLOW), (False, "(invalid)"))


class Echo:
    """A tiny upstream that echoes what it receives."""

    async def start(self):
        self.server = await asyncio.start_server(self.handle, "127.0.0.1", 0)
        self.port = self.server.sockets[0].getsockname()[1]

    async def handle(self, reader, writer):
        try:
            while data := await reader.read(1024):
                writer.write(data)
                await writer.drain()
        finally:
            writer.close()

    async def stop(self):
        self.server.close()
        await self.server.wait_closed()


async def request(port, head, extra=b""):
    reader, writer = await asyncio.open_connection("127.0.0.1", port)
    writer.write(head + extra)
    await writer.drain()
    line = await asyncio.wait_for(reader.readline(), 5)
    return reader, writer, line


class Forwarding(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.echo = Echo()
        await self.echo.start()
        self.addAsyncCleanup(self.echo.stop)

    async def make_relay(self, resolver=None, forbidden=None, **limits):
        async def default_resolver(host, port):
            return ["93.184.216.34"]

        async def open_to_echo(ip, port):
            return await asyncio.open_connection("127.0.0.1", self.echo.port)

        server = relay.Relay(
            ALLOW,
            resolver=resolver or default_resolver,
            forbidden=forbidden if forbidden is not None else (lambda ip: False),
            opener=open_to_echo,
            **limits,
        )
        await server.start("127.0.0.1", 0)
        self.addAsyncCleanup(server.stop)
        return server

    async def test_forwarding_and_counts_against_local_fake_upstream(self):
        server = await self.make_relay()
        reader, writer, line = await request(server.port, b"CONNECT allowed.test:443 HTTP/1.1\r\nHost: allowed.test:443\r\n\r\n")
        self.assertTrue(line.startswith(b"HTTP/1.1 200"), line)
        await reader.readuntil(b"\r\n")
        writer.write(b"hello")
        await writer.drain()
        self.assertEqual(await asyncio.wait_for(reader.readexactly(5), 5), b"hello")
        writer.close()

        _, w2, line2 = await request(server.port, b"CONNECT other.test:443 HTTP/1.1\r\nHost: other.test:443\r\n\r\n")
        self.assertTrue(line2.startswith(b"HTTP/1.1 403"), line2)
        w2.close()
        summary = server.summary()
        self.assertEqual(summary["allowed"], {"allowed.test": 1})
        self.assertEqual(summary["refused"], {"other.test": 1})

    async def test_allowed_host_resolving_to_loopback_is_refused_by_default(self):
        async def loopback(host, port):
            return ["127.0.0.1"]

        server = await self.make_relay(resolver=loopback, forbidden=relay.is_forbidden_address)
        _, writer, line = await request(server.port, b"CONNECT allowed.test:443 HTTP/1.1\r\n\r\n")
        self.assertTrue(line.startswith(b"HTTP/1.1 403"), line)
        writer.close()
        self.assertEqual(server.summary()["refused"], {"allowed.test": 1})
        self.assertEqual(server.summary()["allowed"], {})

    async def test_one_private_address_among_several_refuses_the_host(self):
        async def mixed(host, port):
            return ["93.184.216.34", "10.0.0.7"]

        server = await self.make_relay(resolver=mixed, forbidden=relay.is_forbidden_address)
        _, writer, line = await request(server.port, b"CONNECT allowed.test:443 HTTP/1.1\r\n\r\n")
        self.assertTrue(line.startswith(b"HTTP/1.1 403"), line)
        writer.close()

    async def test_non_connect_and_wrong_port_are_refused(self):
        server = await self.make_relay()
        for head in [b"GET http://allowed.test/ HTTP/1.1\r\n\r\n", b"CONNECT allowed.test:80 HTTP/1.1\r\n\r\n"]:
            _, writer, line = await request(server.port, head)
            self.assertTrue(line.startswith(b"HTTP/1.1 4"), line)
            writer.close()
        self.assertEqual(server.summary()["allowed"], {})

    async def test_oversized_header_gets_no_tunnel(self):
        server = await self.make_relay()
        reader, writer = await asyncio.open_connection("127.0.0.1", server.port)
        writer.write(b"CONNECT allowed.test:443 HTTP/1.1\r\n" + b"X: " + b"a" * 9000 + b"\r\n\r\n")
        await writer.drain()
        data = await asyncio.wait_for(reader.read(100), 5)
        self.assertNotIn(b"200", data)
        writer.close()

    async def test_connections_over_the_limit_are_dropped(self):
        server = await self.make_relay(max_connections=2)
        held = []
        for _ in range(2):
            reader, writer, line = await request(server.port, b"CONNECT allowed.test:443 HTTP/1.1\r\n\r\n")
            self.assertTrue(line.startswith(b"HTTP/1.1 200"), line)
            held.append(writer)
        reader, writer = await asyncio.open_connection("127.0.0.1", server.port)
        writer.write(b"CONNECT allowed.test:443 HTTP/1.1\r\n\r\n")
        try:
            data = await asyncio.wait_for(reader.read(100), 5)
        except ConnectionResetError:
            data = b""  # dropped with the request unread: the OS may reset
        self.assertEqual(data, b"")
        self.assertEqual(server.summary()["refused"], {"(over-limit)": 1})
        for w in held + [writer]:
            w.close()

    async def test_summary_is_one_json_line_and_caps_distinct_hosts_at_100(self):
        server = await self.make_relay()
        for i in range(120):
            server.record(False, f"h{i}.test")
        summary = server.summary()
        self.assertLessEqual(len(summary["refused"]), 101)
        self.assertEqual(sum(summary["refused"].values()), 120)
        line = relay.summary_line(summary)
        self.assertEqual(line.count("\n"), 0)
        self.assertTrue(line.startswith("CTXY-RELAY-SUMMARY "))
        self.assertEqual(json.loads(line.split(" ", 1)[1]), summary)


class Process(unittest.TestCase):
    script = os.path.join(os.path.dirname(__file__), "..", "relay.py")

    def test_sigterm_prints_exactly_one_summary_line_and_exits_zero(self):
        import signal
        import socket
        import subprocess

        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            port = probe.getsockname()[1]
        proc = subprocess.Popen(
            [sys.executable, "-I", "-B", self.script, "--listen", f"127.0.0.1:{port}", "--allow", "api.anthropic.com"],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
        )
        try:
            self.assertEqual(proc.stderr.readline().strip(), "CTXY-RELAY-READY")
            proc.send_signal(signal.SIGTERM)
            out, _ = proc.communicate(timeout=10)
        finally:
            proc.kill()
        self.assertEqual(proc.returncode, 0)
        self.assertEqual(out.strip().count("\n"), 0)
        self.assertEqual(out.strip(), 'CTXY-RELAY-SUMMARY {"allowed":{},"refused":{}}')

    def test_invalid_allow_host_exits_with_2_and_prints_nothing_to_stdout(self):
        import subprocess

        done = subprocess.run(
            [sys.executable, "-I", "-B", self.script, "--allow", "1.2.3.4"],
            capture_output=True, text=True, timeout=10,
        )
        self.assertEqual(done.returncode, 2)
        self.assertEqual(done.stdout, "")


if __name__ == "__main__":
    unittest.main()
