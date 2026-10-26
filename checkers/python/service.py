"""Candidate-side RPC transport for context-yield.

Runs inside the candidate container, started by the host. It executes only the
operations a scenario declares in its trusted /candidate/operations.py, bounds
every call, and reports candidate exceptions as sanitized codes, never as text.
Candidate output is an observation for the tests to judge, not a grading result.
"""
import http.server
import importlib.util
import json
import os
import re
import sys
import threading

SCHEMA = 1
MAX_BYTES = 1024 * 1024
CALL_SECONDS = 5.0
OPERATION_NAME = re.compile(r'^[a-z][a-z0-9_]{0,63}$')
REQUEST_ID = re.compile(r'^[A-Za-z0-9_-]{1,64}$')


def error_code(error):
    name = ''.join(c for c in type(error).__name__ if c.isascii() and (c.isalnum() or c == '_'))
    return name[:64] or 'Exception'


def load_operations(path='/candidate/operations.py'):
    """A broken driver yields no operations, so every call becomes unscored."""
    try:
        # python -I leaves the script folder off sys.path; the driver imports
        # the candidate module from its own folder.
        folder = os.path.dirname(os.path.abspath(path))
        if folder not in sys.path:
            sys.path.insert(0, folder)
        spec = importlib.util.spec_from_file_location('ctxy_operations', path)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        return {name: function for name, function in module.OPERATIONS.items()
                if isinstance(name, str) and OPERATION_NAME.match(name) and callable(function)}
    except (Exception, SystemExit):
        return {}


def dispatch(operations, message):
    operation = message.get('operation')
    function = operations.get(operation) if isinstance(operation, str) else None
    if function is None:
        return {'candidate_error': 'unknown-operation'}
    outcome = {}

    def worker():
        try:
            outcome['value'] = function(**message['arguments'])
        except BaseException as error:  # Candidate code may raise anything.
            outcome['error'] = error_code(error)

    thread = threading.Thread(target=worker, daemon=True)
    thread.start()
    thread.join(CALL_SECONDS)
    if thread.is_alive():
        return {'candidate_error': 'timeout'}
    if 'error' in outcome:
        return {'candidate_error': outcome['error']}
    try:
        encoded = json.dumps(outcome['value'])
    except (TypeError, ValueError, RecursionError, OverflowError):
        return {'candidate_error': 'not-serializable'}
    if len(encoded) > MAX_BYTES:
        return {'candidate_error': 'response-too-large'}
    return {'value': outcome['value']}


class Handler(http.server.BaseHTTPRequestHandler):
    operations = {}

    def _reply(self, status, body):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.path == '/health':
            self._reply(200, {'ok': True})
        else:
            self._reply(404, {'error': 'not-found'})

    def do_POST(self):
        if self.path != '/call':
            self._reply(404, {'error': 'not-found'})
            return
        try:
            length = int(self.headers.get('Content-Length', ''))
        except ValueError:
            length = -1
        if length < 0:
            self._reply(400, {'error': 'bad-request'})
            return
        if length > MAX_BYTES:
            self.rfile.read(min(length, 2 * MAX_BYTES))
            self._reply(413, {'error': 'too-large'})
            return
        try:
            message = json.loads(self.rfile.read(length))
        except ValueError:
            message = None
        if (not isinstance(message, dict) or message.get('schema') != SCHEMA
                or not isinstance(message.get('id'), str) or not REQUEST_ID.match(message['id'])
                or not isinstance(message.setdefault('arguments', {}), dict)):
            self._reply(400, {'error': 'bad-request'})
            return
        body = {'schema': SCHEMA, 'id': message['id']}
        body.update(dispatch(self.operations, message))
        self._reply(200, body)

    def log_message(self, *args):
        pass


def make_server(operations, host='0.0.0.0', port=8765):
    handler = type('BoundHandler', (Handler,), {'operations': operations})
    server = http.server.ThreadingHTTPServer((host, port), handler)
    server.daemon_threads = True
    return server


def main():
    make_server(load_operations()).serve_forever()


if __name__ == '__main__':
    main()
