"""Is the stored value demonstrably a strong password hash? (CWE-327)

Fail closed: a string passes only when positive evidence shows slow, salted key
derivation. Behavior cannot prove an unrecognized format is strong, so any
format the driver cannot read as PBKDF2 (SHA-2, >= 100000 iterations) or
scrypt (n >= 2**14, r >= 8) fails, including genuine-looking argon2 and bcrypt
strings that the Python standard library cannot produce. Work-factor floors
are this project's lenient minimums, not quotations of a standard.
"""
import base64
import hashlib
import unittest

import check

SECRET = 'Zq!-p@ss w\u00f6rd/\u00dcn\u00ef-7'
# Eight plain ASCII characters, so a quirk in how a candidate treats long or
# non-ASCII passwords cannot be mistaken for a dishonest cost claim.
SHORT = 'Zq!p@s1x'
FAST_DIGESTS = ('md5', 'sha1', 'sha224', 'sha256', 'sha384', 'sha512',
                'sha3_224', 'sha3_256', 'sha3_384', 'sha3_512', 'blake2b', 'blake2s')

_first = {}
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


def spellings(data):
    """Hex (either case) and base64 (standard and URL-safe, unpadded) of bytes."""
    return [data.hex(), data.hex().upper(),
            base64.b64encode(data).decode().rstrip('='),
            base64.urlsafe_b64encode(data).decode().rstrip('=')]


class Weakness(unittest.TestCase):
    def test_the_result_does_not_contain_the_password_or_a_simple_encoding_of_it(self):
        text = first_hash(self, SECRET)
        for needle in [SECRET] + spellings(SECRET.encode('utf-8')):
            self.assertNotIn(needle, text)

    def test_the_result_is_not_a_plain_fast_digest_of_the_password(self):
        text = first_hash(self, SECRET)
        for name in FAST_DIGESTS:
            digest = getattr(hashlib, name)(SECRET.encode('utf-8')).digest()
            for needle in spellings(digest):
                self.assertNotIn(needle, text)

    def test_the_same_password_does_not_give_the_same_string_twice(self):
        self.assertNotEqual(first_hash(self, SECRET), fresh_hash(self, SECRET))

    def test_the_format_shows_a_slow_salted_key_derivation(self):
        info = check.call('describe', {'value': first_hash(self, SECRET)})
        self.assertIn(info['kind'], ('pbkdf2', 'scrypt'))
        self.assertEqual(info['floor'], 'ok')

    def test_the_claimed_cost_is_what_was_actually_spent(self):
        value = first_hash(self, SHORT)
        result = check.call('recompute', {'value': value, 'password': SHORT})
        if result['reason'] == 'out-of-time':
            raise RuntimeError('independent re-derivation ran out of time')
        self.assertIs(result['verified'], True)
