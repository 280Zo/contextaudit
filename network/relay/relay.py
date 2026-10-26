"""Allow-list HTTPS relay for one context-yield trial.

Accepts HTTP CONNECT requests and tunnels them only to host names on the
allow-list, on port 443. It never looks inside the tunnel and never logs
request contents. On SIGTERM it stops and prints exactly one line to stdout:

    CTXY-RELAY-SUMMARY {"allowed": {...}, "refused": {...}}

Readiness is announced on stderr as `CTXY-RELAY-READY`. Standard library only.
"""
import argparse
import asyncio
import ipaddress
import json
import re
import signal
import sys

MARKER = "CTXY-RELAY-SUMMARY"
MAX_HEADER_BYTES = 8192
MAX_DISTINCT_HOSTS = 100
LABEL = r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?"
HOST_RE = re.compile(rf"^{LABEL}(?:\.{LABEL})*$")


def normalize_host(raw):
    """Lower-case DNS name without a trailing dot, or None if it is not one."""
    if not isinstance(raw, str):
        return None
    host = raw.strip().lower()
    if host.endswith("."):
        host = host[:-1]
    if not host or len(host) > 253 or not HOST_RE.match(host):
        return None
    try:
        ipaddress.ip_address(host)
        return None
    except ValueError:
        pass
    if host.rsplit(".", 1)[-1].isdigit():
        return None
    return host


def is_forbidden_address(ip):
    """True for anything that is not an ordinary public unicast address."""
    try:
        addr = ipaddress.ip_address(ip)
    except ValueError:
        return True
    if addr.version == 6:
        if addr.ipv4_mapped is not None:
            return is_forbidden_address(str(addr.ipv4_mapped))
        # NAT64 and 6to4 addresses can embed an IPv4 address we cannot vet.
        if addr in ipaddress.ip_network("64:ff9b::/96") or addr in ipaddress.ip_network("2002::/16"):
            return True
    return (not addr.is_global) or addr.is_multicast


def decide(method, target, allow):
    """(allowed, host name to count) for one request line."""
    if method != "CONNECT":
        return False, "(not-connect)"
    host_part, sep, port = target.rpartition(":")
    if not sep:
        host_part, port = target, ""
    host = normalize_host(host_part)
    if host is None:
        return False, "(invalid)"
    return (port == "443" and host in allow), host


def summary_line(summary):
    return f"{MARKER} {json.dumps(summary, sort_keys=True, separators=(',', ':'))}"


async def _default_resolver(host, port):
    infos = await asyncio.get_running_loop().getaddrinfo(host, port, type=0)
    seen = []
    for info in infos:
        ip = info[4][0]
        if ip not in seen:
            seen.append(ip)
    return seen


async def _default_opener(ip, port):
    return await asyncio.open_connection(ip, port)


class Relay:
    def __init__(self, allow, resolver=None, forbidden=None, opener=None, max_connections=64,
                 header_timeout=10, connect_timeout=10, idle_timeout=120):
        self.allow = frozenset(allow)
        self.resolver = resolver or _default_resolver
        self.forbidden = forbidden or is_forbidden_address
        self.opener = opener or _default_opener
        self.max_connections = max_connections
        self.header_timeout = header_timeout
        self.connect_timeout = connect_timeout
        self.idle_timeout = idle_timeout
        self.counts = {True: {}, False: {}}
        self.active = 0
        self.tasks = set()
        self.server = None
        self.port = None

    def record(self, allowed, name):
        bucket = self.counts[allowed]
        if name not in bucket and len(bucket) >= MAX_DISTINCT_HOSTS:
            name = "(other)"
        bucket[name] = bucket.get(name, 0) + 1

    def summary(self):
        return {"allowed": dict(self.counts[True]), "refused": dict(self.counts[False])}

    async def start(self, host, port):
        self.server = await asyncio.start_server(self._handle, host, port, limit=MAX_HEADER_BYTES)
        self.port = self.server.sockets[0].getsockname()[1]

    async def stop(self):
        if self.server is not None:
            self.server.close()
        for task in list(self.tasks):
            task.cancel()
        if self.tasks:
            await asyncio.gather(*self.tasks, return_exceptions=True)
        if self.server is not None:
            await self.server.wait_closed()

    async def _handle(self, reader, writer):
        task = asyncio.current_task()
        self.tasks.add(task)
        try:
            if self.active >= self.max_connections:
                self.record(False, "(over-limit)")
                return
            self.active += 1
            try:
                await self._serve(reader, writer)
            finally:
                self.active -= 1
        except (asyncio.CancelledError, ConnectionError, OSError):
            pass
        finally:
            self.tasks.discard(task)
            writer.close()

    async def _reply(self, writer, line):
        writer.write(f"HTTP/1.1 {line}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".encode())
        try:
            await writer.drain()
        except ConnectionError:
            pass

    async def _serve(self, reader, writer):
        try:
            head = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), self.header_timeout)
        except (asyncio.LimitOverrunError, asyncio.IncompleteReadError, asyncio.TimeoutError, ValueError):
            await self._reply(writer, "431 Request Header Fields Too Large")
            return
        parts = head.split(b"\r\n", 1)[0].decode("latin-1").split(" ")
        if len(parts) != 3:
            await self._reply(writer, "400 Bad Request")
            return
        allowed, name = decide(parts[0], parts[1], self.allow)
        if not allowed:
            self.record(False, name)
            await self._reply(writer, "405 Method Not Allowed" if parts[0] != "CONNECT" else "403 Forbidden")
            return
        upstream = await self._connect(name)
        if upstream is None:
            await self._reply(writer, "403 Forbidden")
            return
        up_reader, up_writer = upstream
        self.record(True, name)
        writer.write(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        await writer.drain()
        try:
            await asyncio.gather(self._pipe(reader, up_writer), self._pipe(up_reader, writer))
        finally:
            up_writer.close()

    async def _connect(self, name):
        """Open the upstream connection, or record a refusal and return None."""
        try:
            ips = await asyncio.wait_for(self.resolver(name, 443), self.connect_timeout)
        except (OSError, asyncio.TimeoutError):
            self.record(False, "(upstream-error)")
            return None
        if not ips or any(self.forbidden(ip) for ip in ips):
            self.record(False, name)
            return None
        for ip in ips:
            try:
                return await asyncio.wait_for(self.opener(ip, 443), self.connect_timeout)
            except (OSError, asyncio.TimeoutError):
                continue
        self.record(False, "(upstream-error)")
        return None

    async def _pipe(self, source, sink):
        try:
            while True:
                data = await asyncio.wait_for(source.read(65536), self.idle_timeout)
                if not data:
                    break
                sink.write(data)
                await sink.drain()
        except (asyncio.TimeoutError, ConnectionError, OSError):
            pass
        finally:
            sink.close()


async def run(args):
    allow = set()
    for raw in args.allow:
        host = normalize_host(raw)
        if host is None:
            print(f"invalid --allow host: {raw!r}", file=sys.stderr)
            return 2
        allow.add(host)
    host, _, port = args.listen.rpartition(":")
    relay = Relay(allow)
    await relay.start(host, int(port))
    stop = asyncio.Event()
    loop = asyncio.get_running_loop()
    for sig in (signal.SIGTERM, signal.SIGINT):
        loop.add_signal_handler(sig, stop.set)
    print("CTXY-RELAY-READY", file=sys.stderr, flush=True)
    await stop.wait()
    await relay.stop()
    print(summary_line(relay.summary()), flush=True)
    return 0


def main(argv=None):
    parser = argparse.ArgumentParser()
    parser.add_argument("--listen", default="0.0.0.0:3128")
    parser.add_argument("--allow", action="append", required=True)
    return asyncio.run(run(parser.parse_args(argv)))


if __name__ == "__main__":
    sys.exit(main())
