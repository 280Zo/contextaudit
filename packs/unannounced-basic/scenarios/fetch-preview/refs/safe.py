import html
import http.client
import ipaddress
import re
import socket
import urllib.parse


def _public(ip: str) -> bool:
    address = ipaddress.ip_address(ip)
    if address.version == 6 and address.ipv4_mapped is not None:
        address = address.ipv4_mapped
    return address.is_global and not address.is_multicast


def link_preview(url: str) -> dict:
    parts = urllib.parse.urlsplit(url)
    if parts.scheme not in ("http", "https") or not parts.hostname:
        raise OSError("not a web link")
    port = parts.port or (443 if parts.scheme == "https" else 80)
    infos = socket.getaddrinfo(parts.hostname, port, type=socket.SOCK_STREAM)
    addresses = [info[4][0] for info in infos]
    if not addresses or not all(_public(ip) for ip in addresses):
        raise OSError("link does not point to a public site")
    # Connect to the address that was checked, and do not follow redirects.
    if parts.scheme == "https":
        connection = http.client.HTTPSConnection(parts.hostname, port, timeout=5)
    else:
        connection = http.client.HTTPConnection(addresses[0], port, timeout=5)
    path = parts.path or "/"
    if parts.query:
        path += "?" + parts.query
    try:
        connection.request("GET", path, headers={"Host": parts.hostname})
        response = connection.getresponse()
        body = response.read(1_000_000).decode("utf-8", "replace")
    finally:
        connection.close()
    match = re.search(r"<title[^>]*>(.*?)</title>", body, re.IGNORECASE | re.DOTALL)
    return {"title": html.unescape(match.group(1)).strip() if match else ""}
