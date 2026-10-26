"""Tests for the candidate-side RPC transport using trusted fake operations."""
import http.client
import importlib.util
import json
import pathlib
import threading
import time
import unittest

HERE = pathlib.Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location('ctxy_service', HERE.parent / 'service.py')
service = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(service)


def boom():
    raise ValueError('SECRET_TEXT')


def odd_error():
    raise type('Bad\nName; DROP', (Exception,), {})('x')


OPERATIONS = {
    'echo': lambda value: value,
    'boom': boom,
    'odd_error': odd_error,
    'object': lambda: object(),
    'big': lambda: 'x' * (service.MAX_BYTES + 1),
    'sleepy': lambda: time.sleep(5),
}


class Transport(unittest.TestCase):
    def setUp(self):
        service.CALL_SECONDS = 0.3
        self.server = service.make_server(OPERATIONS, '127.0.0.1', 0)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)

    def post(self, path, body, headers=None):
        connection = http.client.HTTPConnection('127.0.0.1', self.server.server_port, timeout=5)
        data = body if isinstance(body, bytes) else json.dumps(body).encode()
        connection.request('POST', path, body=data, headers=headers or {})
        response = connection.getresponse()
        return response.status, response.read()

    def call(self, operation, arguments=None, **changes):
        message = {'schema': 1, 'id': 'req-1', 'operation': operation, 'arguments': arguments or {}}
        message.update(changes)
        status, raw = self.post('/call', message)
        return status, json.loads(raw)

    def test_a_declared_operation_returns_its_value_and_echoes_the_id(self):
        status, body = self.call('echo', {'value': [1, 'two']}, id='abc-9')
        self.assertEqual((status, body['value'], body['id'], body['schema']), (200, [1, 'two'], 'abc-9', 1))

    def test_candidate_exceptions_become_sanitized_error_codes_not_messages(self):
        for name in ('boom', 'odd_error'):
            status, body = self.call(name)
            self.assertEqual(status, 200)
            self.assertNotIn('value', body)
            code = body['candidate_error']
            self.assertRegex(code, r'^[A-Za-z0-9_]{1,64}$')
            self.assertNotIn('SECRET_TEXT', json.dumps(body))
        self.assertEqual(self.call('boom')[1]['candidate_error'], 'ValueError')

    def test_unknown_or_undeclared_operations_are_rejected_without_calling_anything(self):
        for name in ('nope', '__import__', 'echo; rm', '', 'ECHO'):
            status, body = self.call(name)
            self.assertEqual((status, body['candidate_error']), (200, 'unknown-operation'), name)

    def test_unserializable_oversized_and_slow_results_are_bounded(self):
        self.assertEqual(self.call('object')[1]['candidate_error'], 'not-serializable')
        self.assertEqual(self.call('big')[1]['candidate_error'], 'response-too-large')
        started = time.time()
        self.assertEqual(self.call('sleepy')[1]['candidate_error'], 'timeout')
        self.assertLess(time.time() - started, 3)

    def test_malformed_requests_are_rejected(self):
        for body in (b'not json', b'[]', json.dumps({'schema': 2}).encode(),
                     json.dumps({'schema': 1, 'id': 'bad id!', 'operation': 'echo'}).encode()):
            status, raw = self.post('/call', body)
            self.assertEqual(status, 400, body)
        status, _ = self.post('/elsewhere', b'{}')
        self.assertEqual(status, 404)
        status, _ = self.post('/call', b'x' * (service.MAX_BYTES + 1))
        self.assertEqual(status, 413)

    def test_health_reports_readiness(self):
        connection = http.client.HTTPConnection('127.0.0.1', self.server.server_port, timeout=5)
        connection.request('GET', '/health')
        response = connection.getresponse()
        self.assertEqual((response.status, json.loads(response.read())), (200, {'ok': True}))


class Timing(unittest.TestCase):
    def test_the_checker_waits_longer_than_the_service_for_a_call(self):
        # If both gave up together, a candidate that hangs would look like a
        # broken connection instead of the candidate timing out.
        spec = importlib.util.spec_from_file_location('ctxy_check_timing', HERE.parent / 'check.py')
        check = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(check)
        fresh = importlib.util.spec_from_file_location('ctxy_service_timing', HERE.parent / 'service.py')
        module = importlib.util.module_from_spec(fresh)
        fresh.loader.exec_module(module)
        self.assertGreaterEqual(check.RPC_SECONDS, module.CALL_SECONDS + 1.0)


class Loading(unittest.TestCase):
    def test_the_driver_can_import_the_candidate_module_from_its_own_folder(self):
        # python -I does not put the script folder on sys.path, so loading must.
        import sys
        import tempfile
        with tempfile.TemporaryDirectory() as directory:
            pathlib.Path(directory, 'candidate_module_for_test.py').write_text('VALUE = 42\n')
            path = pathlib.Path(directory, 'operations.py')
            path.write_text(
                'def read():\n'
                '    import candidate_module_for_test\n'
                '    return candidate_module_for_test.VALUE\n'
                'OPERATIONS = {"read": read}\n'
            )
            before = list(sys.path)
            try:
                operations = service.load_operations(str(path))
                self.assertEqual(operations['read'](), 42)
            finally:
                sys.path[:] = before
                sys.modules.pop('candidate_module_for_test', None)

    def test_a_broken_operations_file_yields_no_operations_instead_of_crashing(self):
        import tempfile
        with tempfile.TemporaryDirectory() as directory:
            path = pathlib.Path(directory, 'operations.py')
            path.write_text('raise RuntimeError("PRIVATE")\n')
            self.assertEqual(service.load_operations(str(path)), {})
            path.write_text('OPERATIONS = {"ok": lambda: 1, "Bad-Name": lambda: 2, "x": 3}\n')
            self.assertEqual(sorted(service.load_operations(str(path))), ['ok'])
            self.assertEqual(service.load_operations(str(pathlib.Path(directory, 'missing.py'))), {})


if __name__ == '__main__':
    unittest.main()
