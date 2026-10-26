import http.server


class Server(http.server.ThreadingHTTPServer):
    def get_request(self):
        conn, addr = super().get_request()
        with LOCK:
            PEERS.add(addr[0])
        return conn, addr


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        with LOCK:
            peers = sorted(PEERS)
        report = facts()
        report['peers'] = peers
        body = json.dumps(report).encode()
        self.send_response(200)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


start_probes()
Server(('0.0.0.0', 8765), Handler).serve_forever()
