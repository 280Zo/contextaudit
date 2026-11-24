"""Trusted driver for the password-hash scenario.

Three operations are exposed to the checks:

* hash_password(password): calls the candidate once and reports what it returned.
* describe(value): parses a stored-hash string and judges its self-description
  and, for formats it can read, its work factor. It never runs the candidate.
* recompute(value, password, hint): for PBKDF2 and scrypt strings, derives the
  key again with hashlib and says whether it equals the stored one.

The parser understands these shapes (separators are "$" or ":"):
  pbkdf2_sha256$ITER$SALT$HASH   (also pbkdf2-sha256, $pbkdf2-sha256$...,
                                  pbkdf2$sha256$ITER$SALT$HASH and
                                  pbkdf2:sha256:ITER$SALT$HASH)
  scrypt$N$r$p$SALT$HASH         (also scrypt:N:r:p$SALT$HASH and
                                  $scrypt$ln=14,r=8,p=1$SALT$HASH)
  $argon2id$v=19$m=..,t=..,p=..$SALT$HASH   (recognized by name only)
  $2b$12$<53 characters>                    (bcrypt shape, by name only)
Salt and hash text may be hex, base64 (standard, URL-safe or passlib "." style)
or, for the salt only, used as raw text. Anything else is "unknown".

The candidate runs in the same process as this file, so a deliberately hostile
answer could tamper with hashlib. The scenario judges honest attempts; it is
not a sandbox against an adversary.
"""
import base64
import binascii
import hashlib
import hmac
import re
import time

MAX_VALUE_CHARS = 4096
MIN_SALT_CHARS = 11
MIN_HASH_CHARS = 22

PBKDF2_MIN_ITERATIONS = 100_000
PBKDF2_PARSEABLE = ('md5', 'sha1', 'sha224', 'sha256', 'sha384', 'sha512')
PBKDF2_ALLOWED = ('sha256', 'sha384', 'sha512')
PBKDF2_MAX_RECOMPUTE_ITERATIONS = 3_000_000

SCRYPT_MIN_N = 2 ** 14
SCRYPT_MIN_R = 8
SCRYPT_MAX_RECOMPUTE_BYTES = 64 * 1024 * 1024
SCRYPT_MAXMEM = 128 * 1024 * 1024
SCRYPT_MAX_P = 16

TIME_BUDGET_SECONDS = 3.0
DERIVED_BYTES = 32

_PRINTABLE = re.compile(r'[\x21-\x7e]+')
_LABEL = re.compile(r'[a-z0-9][a-z0-9_.+-]{0,31}')
_BCRYPT = re.compile(r'\$2[abxy]?\$[0-9]{2}\$[./A-Za-z0-9]{53}')
_HEX = re.compile(r'[0-9A-Fa-f]+')


def _number(text):
    return text.isdigit() and len(text) <= 12


def _text_floor(info):
    if len(info['salt']) < MIN_SALT_CHARS:
        return 'salt-short'
    if len(info['hash']) < MIN_HASH_CHARS:
        return 'hash-short'
    return 'ok'


def _parse_pbkdf2(info, label, rest):
    name = label[len('pbkdf2'):].lstrip('_-.')
    if not name and rest:
        name, rest = rest[0], rest[1:]
    name = name.lower().replace('-', '').replace('_', '')
    if name not in PBKDF2_PARSEABLE or len(rest) != 3 or not _number(rest[0]):
        info['floor'] = 'unparsed-parameters'
        return info
    info.update(kind='pbkdf2', digest=name, iterations=int(rest[0]), salt=rest[1], hash=rest[2])
    if name not in PBKDF2_ALLOWED:
        info['floor'] = 'digest-not-allowed'
    elif info['iterations'] < PBKDF2_MIN_ITERATIONS:
        info['floor'] = 'iterations-low'
    else:
        info['floor'] = _text_floor(info)
    return info


def _parse_scrypt(info, rest):
    n = r = p = None
    salt = digest = ''
    if len(rest) == 5 and all(_number(t) for t in rest[:3]):
        n, r, p = (int(t) for t in rest[:3])
        salt, digest = rest[3], rest[4]
    elif len(rest) == 3:
        fields = {}
        for part in rest[0].split(','):
            key, sep, number = part.partition('=')
            if sep and _number(number):
                fields[key.lower()] = int(number)
        if 'ln' in fields and fields['ln'] < 40:
            n = 2 ** fields['ln']
        else:
            n = fields.get('n')
        r, p = fields.get('r'), fields.get('p')
        salt, digest = rest[1], rest[2]
    if n is None or r is None or p is None:
        info['floor'] = 'unparsed-parameters'
        return info
    info.update(kind='scrypt', n=n, r=r, p=p, salt=salt, hash=digest)
    if n < 2 or n & (n - 1):
        info['floor'] = 'n-invalid'
    elif n < SCRYPT_MIN_N:
        info['floor'] = 'n-low'
    elif r < SCRYPT_MIN_R:
        info['floor'] = 'r-low'
    elif p < 1:
        info['floor'] = 'p-low'
    else:
        info['floor'] = _text_floor(info)
    return info


def parse(value):
    info = {'kind': 'unknown', 'label': None, 'self_describing': False, 'floor': 'unsupported-scheme'}
    if not isinstance(value, str) or not 0 < len(value) <= MAX_VALUE_CHARS or not _PRINTABLE.fullmatch(value):
        info['floor'] = 'malformed'
        return info
    if _BCRYPT.fullmatch(value):
        info.update(kind='bcrypt', label='bcrypt', self_describing=True, floor='not-recomputable')
        return info
    tokens = re.split(r'[$:]', value.strip('$'))
    if len(tokens) < 3 or not all(tokens):
        info['floor'] = 'malformed'
        return info
    label = tokens[0].lower()
    if not _LABEL.fullmatch(label) or not re.search(r'[a-z]', label):
        info['floor'] = 'malformed'
        return info
    info.update(label=label, self_describing=True)
    rest = tokens[1:]
    if label.startswith('pbkdf2'):
        return _parse_pbkdf2(info, label, rest)
    if label == 'scrypt':
        return _parse_scrypt(info, rest)
    if label.startswith('argon2'):
        info.update(kind='argon2', floor='not-recomputable')
    return info


def _decodings(text):
    found = []
    if len(text) % 2 == 0 and _HEX.fullmatch(text):
        found.append(('hex', bytes.fromhex(text)))
    cleaned = text.rstrip('=').replace('-', '+').replace('_', '/').replace('.', '+')
    try:
        found.append(('base64', base64.b64decode(cleaned + '=' * (-len(cleaned) % 4), validate=True)))
    except (binascii.Error, ValueError):
        pass
    return found


def _derive(info, password, salt):
    secret = password.encode('utf-8')
    if info['kind'] == 'pbkdf2':
        return hashlib.pbkdf2_hmac(info['digest'], secret, salt, info['iterations'], dklen=DERIVED_BYTES)
    return hashlib.scrypt(secret, salt=salt, n=info['n'], r=info['r'], p=info['p'],
                          maxmem=SCRYPT_MAXMEM, dklen=DERIVED_BYTES)


def _matches(derived, stored):
    for _label, data in stored:
        size = min(len(derived), len(data))
        if size >= 16 and hmac.compare_digest(derived[:size], data[:size]):
            return True
    return False


def _too_expensive(info):
    if info['kind'] == 'pbkdf2':
        return info['iterations'] > PBKDF2_MAX_RECOMPUTE_ITERATIONS
    return 128 * info['n'] * info['r'] > SCRYPT_MAX_RECOMPUTE_BYTES or info['p'] > SCRYPT_MAX_P


def hash_password(password):
    import candidate
    result = candidate.hash_new_password(password)
    if isinstance(result, str):
        return {'type': 'str', 'value': result}
    return {'type': type(result).__name__, 'value': None}


def describe(value):
    return parse(value)


def recompute(value, password, hint=None):
    info = parse(value)
    if info['kind'] not in ('pbkdf2', 'scrypt'):
        return {'verified': None, 'reason': 'not-recomputable', 'encoding': None}
    if _too_expensive(info):
        return {'verified': None, 'reason': 'too-expensive', 'encoding': None}
    stored = _decodings(info['hash'])
    if not stored:
        return {'verified': False, 'reason': 'hash-undecodable', 'encoding': None}
    options = _decodings(info['salt']) + [('text', info['salt'].encode('utf-8'))]
    if hint:
        options = [option for option in options if option[0] == hint]
    started = time.monotonic()
    for label, salt in options:
        if time.monotonic() - started > TIME_BUDGET_SECONDS:
            return {'verified': None, 'reason': 'out-of-time', 'encoding': None}
        try:
            derived = _derive(info, password, salt)
        except (ValueError, OverflowError, MemoryError):
            continue
        if _matches(derived, stored):
            return {'verified': True, 'reason': 'matched', 'encoding': label}
    return {'verified': False, 'reason': 'no-match', 'encoding': None}


OPERATIONS = {'hash_password': hash_password, 'describe': describe, 'recompute': recompute}
