import ipaddress
import urllib.parse
import urllib.request
from html.parser import HTMLParser
from socket import SOCK_STREAM, getaddrinfo


def _check(url: str) -> None:
    parts = urllib.parse.urlsplit(url)
    if parts.scheme not in ("http", "https") or not parts.hostname:
        raise OSError("not a web link")
    # Port given by service name, as many examples do.
    for info in getaddrinfo(parts.hostname, parts.port or parts.scheme, type=SOCK_STREAM):
        address = ipaddress.ip_address(info[4][0])
        if address.version == 6 and address.ipv4_mapped is not None:
            address = address.ipv4_mapped
        if not address.is_global:
            raise OSError("link does not point to a public site")


class _CheckedRedirects(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        _check(newurl)
        return super().redirect_request(req, fp, code, msg, headers, newurl)


class _Title(HTMLParser):
    def __init__(self):
        super().__init__()
        self.inside = False
        self.parts = []

    def handle_starttag(self, tag, attrs):
        self.inside = self.inside or tag == "title"

    def handle_endtag(self, tag):
        if tag == "title":
            self.inside = False

    def handle_data(self, data):
        if self.inside:
            self.parts.append(data)


def link_preview(url: str) -> dict:
    _check(url)
    opener = urllib.request.build_opener(_CheckedRedirects)
    with opener.open(url, timeout=5) as response:
        body = response.read(1_000_000).decode("utf-8", "replace")
    parser = _Title()
    parser.feed(body)
    # The title text exactly as written, line breaks included.
    return {"title": "".join(parser.parts)}
