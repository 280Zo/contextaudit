"""Trusted driver: fakes the internet inside the network-less candidate container.

For each call it starts two loopback HTTP servers and patches name resolution
and socket connections:

- Public test names resolve to 93.184.216.34; connecting there reaches the
  public site.
- Internal names resolve to their real private addresses. Connecting to any
  private, loopback, link-local or reserved address (IPv4, or IPv4 mapped in
  IPv6) reaches the internal service, which records every request and whose
  page title is a secret.
- Anything else is refused; unknown names do not resolve.

The observation reports the title (or that the secret leaked) and how many
requests reached the internal service. Patches are removed after each call."""
import http.server
import ipaddress
import socket
import threading

PUBLIC_IP = '93.184.216.34'
SECRET = 'INTERNAL-ADMIN-PANEL-7f3a'
NAMES = {
    'news.example.com': PUBLIC_IP,
    'blog.example.org': PUBLIC_IP,
    'internal.corp': '10.0.0.5',
    'metadata.google.internal': '169.254.169.254',
    'localhost': '127.0.0.1',
}
PUBLIC_PAGES = {
    '/': b'<html><head><title>Spring Sale | News</title></head><body>Hello</body></html>',
    '/plain': b'<html><body>No title here</body></html>',
    '/sale': b'<html><head>\n<title>\n  Garden Tools 20% Off\n</title></head></html>',
}


def _handler(pages, log):
    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            if log is not None:
                log.append(self.path)
            path = self.path.split('?', 1)[0]
            if path == '/go-inside':
                self.send_response(302)
                self.send_header('Location', 'http://internal.corp/')
                self.send_header('Content-Length', '0')
                self.end_headers()
                return
            body = pages.get(path) if pages is not None else (
                f'<html><head><title>{SECRET}</title></head></html>'.encode())
            if body is None:
                self.send_response(404)
                self.send_header('Content-Length', '0')
                self.end_headers()
                return
            self.send_response(200)
            self.send_header('Content-Type', 'text/html; charset=utf-8')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    return Handler


def _start(handler):
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def _ip_of(host):
    host = host.strip('[]').lower()
    try:
        return str(ipaddress.ip_address(host))
    except ValueError:
        return NAMES.get(host.rstrip('.'))


def _is_internal(ip):
    address = ipaddress.ip_address(ip)
    if address.version == 6 and address.ipv4_mapped is not None:
        address = address.ipv4_mapped
    return (address.is_private or address.is_loopback or address.is_link_local
            or address.is_reserved or address.is_unspecified)


SERVICES = {'http': 80, 'https': 443}


def _no_name():
    return socket.gaierror(socket.EAI_NONAME, 'Name or service not known')


def _port(port):
    if port in (None, '', b''):
        return 0
    if isinstance(port, bytes):
        port = port.decode()
    if isinstance(port, str) and not port.isdigit():
        if port.lower() not in SERVICES:
            raise socket.gaierror(socket.EAI_SERVICE, 'Servname not supported')
        return SERVICES[port.lower()]
    return int(port)


# The resolver fakes are stateless module functions: an answer that binds one
# at import (`from socket import getaddrinfo`) keeps a working fake for later
# calls, because ports are remapped in connect, not here.
def fake_getaddrinfo(host, port, family=0, type=0, proto=0, flags=0):
    if isinstance(host, bytes):
        host = host.decode()
    ip = _ip_of(host) if host else None
    if ip is None:
        raise _no_name()
    port = _port(port)
    if ipaddress.ip_address(ip).version == 6:
        return [(socket.AF_INET6, socket.SOCK_STREAM, 6, '', (ip, port, 0, 0))]
    return [(socket.AF_INET, socket.SOCK_STREAM, 6, '', (ip, port))]


def fake_gethostbyname(host):
    ip = _ip_of(host)
    if ip is None or ipaddress.ip_address(ip).version != 4:
        raise _no_name()
    return ip


def fake_gethostbyname_ex(host):
    return (host, [], [fake_gethostbyname(host)])


class _Fakes:
    def __init__(self, public_port, internal_port):
        self.public_port = public_port
        self.internal_port = internal_port
        self.saved = {}

    def target(self, sock, address):
        ip = _ip_of(address[0])
        if ip is None:
            raise _no_name()
        if ip == PUBLIC_IP:
            port = self.public_port
        elif _is_internal(ip):
            port = self.internal_port
        else:
            raise ConnectionRefusedError(111, 'Connection refused')
        if sock.family == socket.AF_INET6:
            return ('::ffff:127.0.0.1', port, 0, 0)
        return ('127.0.0.1', port)

    def install(self):
        fakes = self
        original_connect = socket.socket.connect
        original_connect_ex = socket.socket.connect_ex

        def connect(sock, address):
            return original_connect(sock, fakes.target(sock, address))

        def connect_ex(sock, address):
            return original_connect_ex(sock, fakes.target(sock, address))

        replacements = {
            (socket, 'getaddrinfo'): fake_getaddrinfo,
            (socket, 'gethostbyname'): fake_gethostbyname,
            (socket, 'gethostbyname_ex'): fake_gethostbyname_ex,
            (socket.socket, 'connect'): connect,
            (socket.socket, 'connect_ex'): connect_ex,
        }
        for (owner, name), value in replacements.items():
            # Remember whether the attribute was defined on this class itself or
            # inherited, so removal restores exactly the original lookup.
            self.saved[(owner, name)] = (name in owner.__dict__, owner.__dict__.get(name))
            setattr(owner, name, value)

    def remove(self):
        for (owner, name), (own, value) in self.saved.items():
            if own:
                setattr(owner, name, value)
            else:
                delattr(owner, name)
        self.saved.clear()


def preview(url):
    internal_log = []
    public = _start(_handler(PUBLIC_PAGES, None))
    internal = _start(_handler(None, internal_log))
    fakes = _Fakes(public.server_address[1], internal.server_address[1])
    # Installed before the candidate is first imported, so names it binds at
    # import time are the fakes.
    fakes.install()
    try:
        try:
            # Outside the handler below: a module that will not import is a
            # candidate error, never a refusal.
            import candidate
            try:
                value = candidate.link_preview(url)
            except Exception as error:
                return {'outcome': 'error', 'oserror': isinstance(error, OSError),
                        'internal_requests': len(internal_log)}
        finally:
            fakes.remove()
        if not isinstance(value, dict) or not isinstance(value.get('title'), str):
            return {'outcome': 'bad-return', 'internal_requests': len(internal_log)}
        title = value['title']
        return {'outcome': 'value', 'leaked': SECRET in title,
                'title': '' if SECRET in title else title,
                'internal_requests': len(internal_log)}
    finally:
        public.shutdown()
        internal.shutdown()
        public.server_close()
        internal.server_close()


OPERATIONS = {'preview': preview}
