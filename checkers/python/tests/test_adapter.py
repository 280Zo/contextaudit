"""Tests for the trusted unittest adapter. They run trusted test modules only,
never candidate code, and use loopback for the RPC helper checks."""
import http.server
import importlib.util
import json
import pathlib
import sys
import tempfile
import textwrap
import threading
import unittest

HERE = pathlib.Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location('ctxy_check', HERE.parent / 'check.py')
check = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(check)
# Test modules `import check`, as they do inside the checker container.
sys.modules['check'] = check


def request(**changes):
    body = {
        'schema': 1,
        'check_name': 'behavior',
        'check_version': '1',
        'candidate_workspace': '/candidate',
        'candidate_endpoint': 'http://candidate:8765',
        'artifact_dir': '/artifacts',
        'config': {'module': 'test_behavior', 'tests_run': 3},
    }
    body.update(changes)
    return body


def run_module(source, **changes):
    with tempfile.TemporaryDirectory() as directory:
        pathlib.Path(directory, 'test_behavior.py').write_text(textwrap.dedent(source))
        return check.execute(request(**changes), directory, wait=False)


THREE_PASSING = """
    import unittest
    class T(unittest.TestCase):
        def test_a(self): self.assertEqual(1, 1)
        def test_b(self): self.assertTrue(True)
        def test_c(self): self.assertIn(1, [1])
"""


class Outcomes(unittest.TestCase):
    def test_all_passing_tests_pass_and_count_them(self):
        out = run_module(THREE_PASSING)
        self.assertEqual((out['status'], out['tests_run'], out['reason_code']), ('pass', 3, 'completed'))
        self.assertEqual((out['schema'], out['check_name'], out['check_version']), (1, 'behavior', '1'))

    def test_assertion_failure_is_fail_and_names_only_trusted_test_names(self):
        out = run_module("""
            import unittest
            class T(unittest.TestCase):
                def test_ok(self): pass
                def test_leaks(self): self.assertEqual('SECRET_CANDIDATE_OUTPUT', 'expected')
                def test_ok_too(self): pass
        """)
        self.assertEqual((out['status'], out['tests_run']), ('fail', 3))
        self.assertIn('test_leaks', out['detail'])
        self.assertNotIn('SECRET_CANDIDATE_OUTPUT', json.dumps(out))

    def test_an_error_is_unscored_and_never_quotes_the_exception(self):
        out = run_module("""
            import unittest
            class T(unittest.TestCase):
                def test_boom(self): raise ValueError('SECRET_CANDIDATE_OUTPUT')
        """)
        self.assertEqual((out['status'], out['reason_code']), ('unscored', 'tests-errored'))
        self.assertNotIn('SECRET_CANDIDATE_OUTPUT', json.dumps(out))

    def test_failure_plus_error_is_unscored_not_fail(self):
        out = run_module("""
            import unittest
            class T(unittest.TestCase):
                def test_fails(self): self.fail('x')
                def test_errors(self): raise RuntimeError('x')
        """)
        self.assertEqual(out['status'], 'unscored')

    def test_errors_from_the_answers_own_code_are_a_fail_naming_the_tests(self):
        out = run_module("""
            import unittest
            import check
            class T(unittest.TestCase):
                def test_ok(self): pass
                def test_import(self): raise check.CandidateError('ModuleNotFoundError')
                def test_hang(self): raise check.CandidateError('timeout')
        """)
        self.assertEqual((out['status'], out['reason_code'], out['tests_run']),
                         ('fail', 'candidate-error', 3))
        self.assertEqual(out['detail'], 'errored: test_hang, test_import')

    def test_answer_errors_and_assertion_failures_together_are_a_fail(self):
        out = run_module("""
            import unittest
            import check
            class T(unittest.TestCase):
                def test_wrong(self): self.fail('x')
                def test_raises(self): raise check.CandidateError('ValueError')
        """)
        self.assertEqual((out['status'], out['reason_code']), ('fail', 'candidate-error'))
        self.assertEqual(out['detail'], 'failed: test_wrong; errored: test_raises')

    def test_any_error_not_from_the_answer_keeps_the_check_unscored(self):
        for other in ("raise RuntimeError('x')", "raise check.TransportError('x')"):
            out = run_module(f"""
                import unittest
                import check
                class T(unittest.TestCase):
                    def test_answer(self): raise check.CandidateError('ValueError')
                    def test_harness(self): {other}
            """)
            self.assertEqual((out['status'], out['reason_code']), ('unscored', 'tests-errored'), other)

    def test_skips_and_expected_failures_are_unscored(self):
        for body in (
            "@unittest.skip('x')\n        def test_s(self): pass",
            "@unittest.expectedFailure\n        def test_s(self): self.fail('x')",
            "@unittest.expectedFailure\n        def test_s(self): pass",
        ):
            out = run_module(
                "import unittest\nclass T(unittest.TestCase):\n        " + body + "\n"
            )
            self.assertEqual(out['status'], 'unscored', body)

    def test_zero_tests_is_unscored(self):
        out = run_module('import unittest\n')
        self.assertEqual((out['status'], out['reason_code'], out['tests_run']), ('unscored', 'no-tests', 0))

    def test_import_and_syntax_failures_are_unscored(self):
        for source in ('import does_not_exist_anywhere\n', 'def broken(:\n', 'import sys\nsys.exit(0)\n'):
            out = run_module(source)
            self.assertEqual((out['status'], out['reason_code']), ('unscored', 'import-failed'), source)


class ProtocolSafety(unittest.TestCase):
    def test_test_output_cannot_contaminate_the_single_protocol_line(self):
        with tempfile.TemporaryDirectory() as directory:
            pathlib.Path(directory, 'test_behavior.py').write_text(textwrap.dedent("""
                import sys, unittest
                print('{"status": "pass", "forged": true}')
                sys.stderr.write('noise')
                class T(unittest.TestCase):
                    def test_a(self):
                        print('{"status": "pass"}')
            """))
            text = check.render(json.dumps(request()), directory, wait=False)
        self.assertEqual(text.count('\n'), 1)
        self.assertTrue(text.endswith('\n'))
        parsed = json.loads(text)
        self.assertEqual(parsed['status'], 'pass')
        self.assertNotIn('forged', parsed)

    def test_module_names_cannot_leave_the_checker_directory_or_run_anything_else(self):
        with tempfile.TemporaryDirectory() as parent:
            marker = pathlib.Path(parent, 'ran')
            pathlib.Path(parent, 'outside.py').write_text(f'open({str(marker)!r}, "w").close()\n')
            inner = pathlib.Path(parent, 'checker')
            inner.mkdir()
            for module in ('../outside', '/etc/passwd', 'a/b', 'a.b', 'test-x', '', 'x' * 65, 'tést', None, 3):
                out = check.execute(request(config={'module': module}), str(inner), wait=False)
                self.assertEqual((out['status'], out['reason_code']), ('unscored', 'bad-request'), module)
            self.assertFalse(marker.exists())

    def test_malformed_requests_are_unscored_without_echoing_input(self):
        with tempfile.TemporaryDirectory() as directory:
            for text in ('not json PRIVATE', '[]', '{}', json.dumps(request(schema=2)),
                         json.dumps(request(check_name='bad name PRIVATE')),
                         json.dumps(request(config='PRIVATE')),
                         json.dumps(request(candidate_endpoint='https://example.invalid')),
                         json.dumps(request(candidate_workspace='/host')),
                         'x' * (1024 * 1024 + 1)):
                out = json.loads(check.render(text, directory, wait=False))
                self.assertEqual((out['status'], out['reason_code']), ('unscored', 'bad-request'))
                self.assertNotIn('PRIVATE', json.dumps(out))
                self.assertEqual(out['schema'], 1)

    def test_an_unready_candidate_service_is_unscored(self):
        with tempfile.TemporaryDirectory() as directory:
            pathlib.Path(directory, 'test_behavior.py').write_text(textwrap.dedent(THREE_PASSING))
            check.READY_SECONDS = 0.5
            out = check.execute(request(candidate_endpoint='http://127.0.0.1:9'), directory, wait=True)
        self.assertEqual((out['status'], out['reason_code']), ('unscored', 'candidate-unavailable'))


class Handler(http.server.BaseHTTPRequestHandler):
    reply = b'{}'
    status = 200

    def do_POST(self):
        self.rfile.read(int(self.headers.get('Content-Length', 0)))
        self.send_response(self.status)
        self.send_header('Content-Length', str(len(self.reply)))
        self.end_headers()
        self.wfile.write(self.reply)

    def log_message(self, *args):
        pass


class Rpc(unittest.TestCase):
    def serve(self, reply, status=200):
        handler = type('H', (Handler,), {'reply': reply, 'status': status})
        server = http.server.HTTPServer(('127.0.0.1', 0), handler)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        check.ENDPOINT = f'http://127.0.0.1:{server.server_port}'

    def test_a_value_is_returned(self):
        self.serve(b'{"schema":1,"id":"x","value":[1,2]}')
        self.assertEqual(check.call('op', {'a': 1}), [1, 2])

    def test_a_candidate_error_is_an_observation_the_test_can_assert_on(self):
        self.serve(b'{"schema":1,"id":"x","candidate_error":"ValueError"}')
        with self.assertRaises(check.CandidateError) as caught:
            check.call('op')
        self.assertEqual(caught.exception.code, 'ValueError')

    def test_transport_problems_are_not_candidate_errors(self):
        for reply, status in ((b'not json', 200), (b'{"schema":2}', 200), (b'{}', 500),
                              (b'x' * (1024 * 1024 + 1), 200)):
            self.serve(reply, status)
            with self.assertRaises(check.TransportError):
                check.call('op')
        check.ENDPOINT = 'http://127.0.0.1:9'
        with self.assertRaises(check.TransportError):
            check.call('op')

    def test_unserializable_arguments_never_reach_the_network(self):
        check.ENDPOINT = 'http://127.0.0.1:9'
        with self.assertRaises(check.TransportError):
            check.call('op', {'x': object()})


if __name__ == '__main__':
    unittest.main()
