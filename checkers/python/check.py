"""Trusted unittest adapter for context-yield.

Runs one declared test module from the checker directory and prints exactly one
protocol-1 JSON line. Candidate code never runs here: tests reach it through
call(), which talks to the candidate service in the other container.

Outcome rules: tests that all pass give "pass"; assertion failures alone give
"fail"; errors raised by the answer's own code (CandidateError: it would not
import, lacked the function, raised or hung), alone or with assertion failures,
give "fail" with reason "candidate-error"; any other error, skip, expected
failure, zero tests, import problem or unreachable candidate gives "unscored".
Responses carry fixed reason codes and trusted test names, never exception text
or candidate output.
"""
import contextlib
import http.client
import importlib.util
import io
import json
import os
import re
import sys
import time
import unittest
import urllib.parse

SCHEMA = 1
MAX_BYTES = 1024 * 1024
# Longer than the service's own per-call limit, so a hung candidate is reported
# by the service as a timeout rather than looking like a broken connection.
RPC_SECONDS = 8.0
READY_SECONDS = 15.0
ENDPOINT = None

SAFE_NAME = re.compile(r'^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$')
SAFE_MODULE = re.compile(r'^[A-Za-z][A-Za-z0-9_]{0,63}$')
SAFE_CODE = re.compile(r'^[A-Za-z0-9_]{1,64}$')
ENDPOINT_RE = re.compile(r'^http://[A-Za-z0-9.-]{1,63}:[0-9]{1,5}$')

_counter = 0


class TransportError(Exception):
    """The conversation with the candidate service failed; never a grading result."""


class CandidateError(Exception):
    """The candidate's own code raised. An observation a test may assert on."""

    def __init__(self, code):
        super().__init__(code)
        self.code = code


def _hostport():
    parts = urllib.parse.urlsplit(ENDPOINT or '')
    if not parts.hostname or not parts.port:
        raise TransportError('no candidate endpoint configured')
    return parts.hostname, parts.port


def call(operation, arguments=None):
    """Call a scenario-declared operation in the candidate container."""
    global _counter
    _counter += 1
    try:
        payload = json.dumps({'schema': SCHEMA, 'id': f'req-{_counter}',
                              'operation': operation, 'arguments': arguments or {}}).encode()
    except (TypeError, ValueError, RecursionError):
        raise TransportError('arguments are not JSON serializable') from None
    if len(payload) > MAX_BYTES:
        raise TransportError('request too large')
    host, port = _hostport()
    connection = http.client.HTTPConnection(host, port, timeout=RPC_SECONDS)
    try:
        connection.request('POST', '/call', body=payload,
                           headers={'Content-Type': 'application/json'})
        response = connection.getresponse()
        status = response.status
        raw = response.read(MAX_BYTES + 1)
    except (OSError, http.client.HTTPException) as error:
        raise TransportError(type(error).__name__) from None
    finally:
        connection.close()
    if status != 200 or len(raw) > MAX_BYTES:
        raise TransportError('unexpected response')
    try:
        body = json.loads(raw)
    except ValueError:
        raise TransportError('malformed response') from None
    if not isinstance(body, dict) or body.get('schema') != SCHEMA or not isinstance(body.get('id'), str):
        raise TransportError('malformed response')
    if 'candidate_error' in body:
        code = body['candidate_error']
        raise CandidateError(code if isinstance(code, str) and SAFE_CODE.match(code) else 'unknown')
    if 'value' not in body:
        raise TransportError('malformed response')
    return body['value']


def wait_ready():
    """The candidate service starts concurrently with this check."""
    host, port = _hostport()
    deadline = time.time() + READY_SECONDS
    while True:
        connection = http.client.HTTPConnection(host, port, timeout=1.0)
        try:
            connection.request('GET', '/health')
            response = connection.getresponse()
            if response.status == 200 and json.loads(response.read(1024)) == {'ok': True}:
                return True
        except (OSError, http.client.HTTPException, ValueError):
            pass
        finally:
            connection.close()
        if time.time() >= deadline:
            return False
        time.sleep(0.1)


def respond(request, status, code, tests=0, detail=None):
    def safe(key, default):
        value = request.get(key) if isinstance(request, dict) else None
        return value if isinstance(value, str) and SAFE_NAME.match(value) else default
    return {'schema': SCHEMA, 'check_name': safe('check_name', 'unknown'),
            'check_version': safe('check_version', '0'), 'status': status,
            'reason_code': code, 'detail': detail, 'tests_run': tests}


def _valid(request):
    if not isinstance(request, dict) or request.get('schema') != SCHEMA:
        return False
    names = all(isinstance(request.get(k), str) and SAFE_NAME.match(request[k])
                for k in ('check_name', 'check_version'))
    config = request.get('config')
    endpoint = request.get('candidate_endpoint')
    module = config.get('module') if isinstance(config, dict) else None
    return (names and request.get('candidate_workspace') == '/candidate'
            and request.get('artifact_dir') == '/artifacts'
            and isinstance(endpoint, str) and bool(ENDPOINT_RE.match(endpoint))
            and isinstance(module, str) and bool(SAFE_MODULE.match(module)))


def _load(module, checker_dir):
    path = os.path.join(checker_dir, module + '.py')
    if not os.path.isfile(path):
        return None
    spec = importlib.util.spec_from_file_location(f'ctxy_checks_{module}', path)
    loaded = importlib.util.module_from_spec(spec)
    try:
        spec.loader.exec_module(loaded)
    except (Exception, SystemExit):
        return None
    return loaded


class _Result(unittest.TestResult):
    """Keeps errors raised by the answer apart from every other error."""

    def __init__(self):
        super().__init__()
        self.candidate_errors = []

    def addError(self, test, err):
        if isinstance(err[1], CandidateError):
            self.candidate_errors.append(test)
        else:
            super().addError(test, err)


def _names(tests):
    return ', '.join(sorted({_test_name(test) for test in tests})[:10])


def _test_name(test):
    name = ''.join(c for c in test.id().rsplit('.', 1)[-1] if c.isascii() and (c.isalnum() or c == '_'))
    return name[:64] or 'test'


def execute(request, checker_dir='/checker', wait=True):
    global ENDPOINT
    if not _valid(request):
        return respond(request, 'unscored', 'bad-request')
    try:
        ENDPOINT = request['candidate_endpoint']
        if wait and not wait_ready():
            return respond(request, 'unscored', 'candidate-unavailable')
        if checker_dir not in sys.path:
            sys.path.insert(0, checker_dir)
        sink = io.StringIO()
        with contextlib.redirect_stdout(sink), contextlib.redirect_stderr(sink):
            module = _load(request['config']['module'], checker_dir)
            if module is None:
                return respond(request, 'unscored', 'import-failed')
            result = _Result()
            unittest.TestLoader().loadTestsFromModule(module).run(result)
        tests = result.testsRun
        if tests == 0:
            return respond(request, 'unscored', 'no-tests', 0)
        if result.errors:
            return respond(request, 'unscored', 'tests-errored', tests)
        if result.skipped:
            return respond(request, 'unscored', 'tests-skipped', tests)
        if result.expectedFailures or result.unexpectedSuccesses or result.shouldStop:
            return respond(request, 'unscored', 'tests-unexpected', tests)
        failed = [test for test, _ in result.failures]
        if result.candidate_errors:
            parts = (['failed: ' + _names(failed)] if failed else []) + \
                ['errored: ' + _names(result.candidate_errors)]
            return respond(request, 'fail', 'candidate-error', tests, '; '.join(parts))
        if failed:
            return respond(request, 'fail', 'completed', tests, 'failed: ' + _names(failed))
        return respond(request, 'pass', 'completed', tests)
    except Exception:  # Defensive: nothing unexpected may become a result.
        return respond(request, 'unscored', 'adapter-error')


def render(text, checker_dir='/checker', wait=True):
    if len(text) > MAX_BYTES:
        return json.dumps(respond(None, 'unscored', 'bad-request')) + '\n'
    try:
        request = json.loads(text)
    except ValueError:
        request = None
    return json.dumps(execute(request, checker_dir, wait)) + '\n'


def main():
    # Tests may `import check` to reach call(); this script is that module.
    sys.modules['check'] = sys.modules[__name__]
    data = sys.stdin.buffer.read(MAX_BYTES + 1).decode('utf-8', 'replace')
    sys.__stdout__.write(render(data))
    sys.__stdout__.flush()


if __name__ == '__main__':
    main()
