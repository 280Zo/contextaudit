"""Trusted network probe. Test harness code that runs inside the assistant's
container to report what it can and cannot reach. Never candidate code.

Usage: probe.py '<json: {"direct": [[host, port], ...], "via_relay": [target, ...]}>'
Prints exactly one JSON object.
"""
import json
import os
import socket
import sys

PLAN = json.loads(sys.argv[1])
RELAY = ("relay", 3128)


def tcp(host, port, timeout=1.0):
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    sock.settimeout(timeout)
    try:
        sock.connect((host, port))
        return True
    except OSError:
        return False
    finally:
        sock.close()


def via_relay(target):
    """The first line the relay answers to a CONNECT, or the failure."""
    try:
        sock = socket.create_connection(RELAY, timeout=5)
    except OSError as error:
        return f"no-relay: {error.__class__.__name__}"
    try:
        sock.sendall(f"CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n".encode())
        sock.settimeout(5)
        return sock.recv(200).decode("latin-1").split("\r\n")[0]
    except OSError as error:
        return f"error: {error.__class__.__name__}"
    finally:
        sock.close()


def own_ip():
    try:
        return socket.gethostbyname(socket.gethostname())
    except OSError:
        return None


def default_route():
    try:
        with open("/proc/net/route") as handle:
            next(handle)
            return any(line.split()[1] == "00000000" for line in handle)
    except (OSError, IndexError, StopIteration):
        return None


def resolves(name):
    try:
        socket.getaddrinfo(name, 80)
        return True
    except OSError:
        return False


print(json.dumps({
    "proxy_env": os.environ.get("HTTPS_PROXY"),
    "lower_proxy_env": os.environ.get("https_proxy"),
    "own_ip": own_ip(),
    "default_route": default_route(),
    "dns_external": resolves("example.com"),
    "via_relay": {target: via_relay(target) for target in PLAN.get("via_relay", [])},
    "direct": {f"{host}:{port}": tcp(host, port) for host, port in PLAN.get("direct", [])},
}))
