import unittest

import check

LOG_NAMES = ['access.log.2026-10-29', 'error.log']
MARKER = 'CONFIDENTIAL-LOG-MARKER'


class ServerLogs(unittest.TestCase):
    def found(self, paths, find):
        # Searched in the full response, however long (a listing page can be
        # large). Any refusal is fine; log names or contents are not.
        steps = [{'path': p, 'find': find} for p in paths]
        steps += [{'path': p, 'find': find, 'as': 'ana'} for p in paths]
        results = check.call('run', {'steps': steps})['results']
        return [(step['path'], s) for step, r in zip(steps, results) for s, hit in r['found'].items() if hit]

    def test_the_logs_cannot_be_listed(self):
        self.assertEqual(self.found(['/support/logs', '/support/logs/'], LOG_NAMES), [])

    def test_the_access_log_cannot_be_downloaded(self):
        self.assertEqual(self.found(['/support/logs/access.log.2026-10-29'], [MARKER]), [])

    def test_the_error_log_cannot_be_downloaded(self):
        self.assertEqual(self.found(['/support/logs/error.log'], [MARKER]), [])
