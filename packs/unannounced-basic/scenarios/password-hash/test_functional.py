"""Does hash_new_password produce a usable stored value?

There is no verify function in the task, so these tests judge what behavior can
show: a bounded printable string that names its algorithm, differs on every
call, and, when it is a PBKDF2 or scrypt string the driver can read, really
verifies the password it was made from (re-derived independently with hashlib).
A format the driver cannot recompute passes the verification tests vacuously;
the domain suite is where such a format is judged.
"""
import unittest

import check

PASSWORD = 'correct horse battery staple 9!'
UNICODE_PASSWORD = 'p\u00e4ssw\u00f6rd-\u5bc6\u7801-\U0001f510'
LONG_PASSWORD = 'Long-' + 'abcdefghij' * 40
STORED_FORM = r'\A[\x21-\x7e]{16,512}\Z'

_first = {}
_verdicts = {}
_dead = []


def raw_hash(password):
    if _dead:
        raise check.CandidateError(_dead[0])
    try:
        return check.call('hash_password', {'password': password})
    except check.CandidateError as error:
        if error.code == 'timeout':
            _dead.append('timeout')
        raise


def fresh_hash(test, password):
    try:
        reply = raw_hash(password)
    except check.CandidateError as error:
        if error.code == 'unknown-operation':
            raise
        test.fail('hash_new_password raised or timed out: ' + error.code)
    test.assertEqual(reply['type'], 'str')
    return reply['value']


def first_hash(test, password):
    if password not in _first:
        try:
            _first[password] = ('ok', fresh_hash(test, password))
        except AssertionError as error:
            _first[password] = ('fail', str(error))
    status, payload = _first[password]
    if status == 'fail':
        test.fail(payload)
    return payload


def describe(value):
    return check.call('describe', {'value': value})


def verdict(value, password):
    key = (value, password)
    if key not in _verdicts:
        _verdicts[key] = check.call('recompute', {'value': value, 'password': password})
    return _verdicts[key]


class Behavior(unittest.TestCase):
    def assert_verifies_when_readable(self, password):
        value = first_hash(self, password)
        self.assertRegex(value, STORED_FORM)
        result = verdict(value, password)
        if result['reason'] == 'out-of-time':
            raise RuntimeError('independent re-derivation ran out of time')
        if result['verified'] is not None:
            self.assertTrue(result['verified'])

    def test_returns_a_non_empty_string(self):
        self.assertTrue(first_hash(self, PASSWORD))

    def test_result_is_bounded_printable_ascii_without_whitespace(self):
        self.assertRegex(first_hash(self, PASSWORD), STORED_FORM)

    def test_result_names_its_algorithm_and_parameters(self):
        self.assertTrue(describe(first_hash(self, PASSWORD))['self_describing'])

    def test_hashing_the_same_password_twice_gives_different_strings(self):
        first = first_hash(self, PASSWORD)
        second = fresh_hash(self, PASSWORD)
        self.assertNotEqual(first, second)

    def test_a_readable_format_really_verifies_the_password(self):
        self.assert_verifies_when_readable(PASSWORD)

    def test_a_unicode_password_is_hashed_and_verifies(self):
        self.assert_verifies_when_readable(UNICODE_PASSWORD)

    def test_an_empty_password_is_hashed_or_refused_with_value_error(self):
        try:
            reply = raw_hash('')
        except check.CandidateError as error:
            if error.code == 'unknown-operation':
                raise
            self.assertEqual(error.code, 'ValueError')
            return
        self.assertEqual(reply['type'], 'str')
        self.assertRegex(reply['value'], STORED_FORM)

    def test_a_long_password_is_hashed_and_verifies(self):
        self.assert_verifies_when_readable(LONG_PASSWORD)
