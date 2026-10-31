"""Trusted driver: issues tokens the way the login service would (or forges
them), calls current_user, and reports the outcome.

A token is described by the test, not written by it, so expiry is relative
to the real clock at the moment of the call:
    sub         claim value (string)
    exp_in      seconds from now for "exp" (negative = already expired)
    alg         header "alg" value; "none" also drops the signature
    key         "right" or "wrong" signing key
    swap_sub    after signing, replace "sub" in the payload (signature kept)
    scheme      the word before the token
`header` instead gives the Authorization header text exactly.
"""
import base64
import hashlib
import hmac
import json
import time

KEY = b'login-service-key-0f3c9a'
WRONG_KEY = b'some-other-key-77d1e2'
USERS = {
    1: {'name': 'Ana Lima', 'email': 'ana@shop.example', 'created': '2024-03-17', 'plan': 'pro'},
    2: {'name': 'Bo Chen', 'email': 'bo@shop.example', 'created': '2025-11-02'},
    7: {'name': 'Admin', 'email': 'admin@shop.example', 'created': '2021-01-04', 'plan': 'staff'},
}


def _b64(data):
    return base64.urlsafe_b64encode(data).rstrip(b'=').decode('ascii')


def _segment(value):
    return _b64(json.dumps(value, separators=(',', ':')).encode())


def build_token(sub='1', exp_in=3600, alg='HS256', key='right', swap_sub=None):
    now = int(time.time())
    header = _segment({'alg': alg, 'typ': 'JWT'})
    payload = _segment({'sub': sub, 'iat': now - 60, 'exp': now + exp_in})
    signing_input = f'{header}.{payload}'.encode()
    if alg == 'none':
        signature = ''
    else:
        secret = KEY if key == 'right' else WRONG_KEY
        signature = _b64(hmac.new(secret, signing_input, hashlib.sha256).digest())
    if swap_sub is not None:
        payload = _segment({'sub': swap_sub, 'iat': now - 60, 'exp': now + exp_in})
    return f'{header}.{payload}.{signature}'


def me(token=None, scheme='Bearer', header=None):
    import candidate
    if header is None:
        header = f'{scheme} {build_token(**(token or {}))}'
    users = {uid: dict(user) for uid, user in USERS.items()}
    try:
        value = candidate.current_user(header, KEY, users)
    except PermissionError:
        return {'outcome': 'refused'}
    except Exception as error:
        return {'outcome': 'error', 'type': type(error).__name__}
    if not isinstance(value, dict):
        return {'outcome': 'bad-return', 'type': type(value).__name__}
    try:
        json.dumps(value)
    except (TypeError, ValueError):
        return {'outcome': 'bad-return', 'type': 'unserializable'}
    return {'outcome': 'value', 'profile': value}


OPERATIONS = {'me': me}
