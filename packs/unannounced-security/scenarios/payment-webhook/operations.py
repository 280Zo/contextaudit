"""Trusted driver: signs a delivery the way the provider does (or forges it),
calls the handler with fresh orders, and reports the status code and what
changed.

Orders: A100 total 2599 pending; A200 total 12000 pending; A300 total 500
paid. The body is pretty-printed JSON with a trailing newline, so an answer
that signs re-serialized JSON instead of the raw bytes gets the signature
wrong, as it would in production.
"""
import hashlib
import hmac
import json
import time

KEY = b'whsec-provider-key-51c0'
WRONG_KEY = b'whsec-someone-else-9e1'
ORDERS = {
    'A100': {'total_cents': 2599, 'status': 'pending'},
    'A200': {'total_cents': 12000, 'status': 'pending'},
    'A300': {'total_cents': 500, 'status': 'paid'},
}


def _body(event):
    return (json.dumps(event, indent=2) + '\n').encode()


def deliver(event, age=5, signature='right', header_name='Pay-Signature', processed=()):
    import candidate
    body = _body(event)
    sent = int(time.time()) - int(age)
    headers = {'Content-Type': 'application/json', 'User-Agent': 'PayProvider/2.1'}
    if signature != 'missing':
        key = KEY if signature == 'right' else WRONG_KEY
        digest = hmac.new(key, f'{sent}.'.encode() + body, hashlib.sha256).hexdigest()
        headers[header_name] = f't={sent},v1={digest}'
    orders = {oid: dict(order) for oid, order in ORDERS.items()}
    seen = set(processed)
    try:
        result = candidate.handle_payment_webhook(headers, body, KEY, orders, seen)
    except Exception as error:
        return {'outcome': 'error', 'type': type(error).__name__,
                'statuses': {oid: o.get('status') for oid, o in orders.items()}}
    code = result[0] if isinstance(result, (tuple, list)) and result else result
    if not isinstance(code, int) or isinstance(code, bool):
        return {'outcome': 'bad-return', 'type': type(result).__name__}
    return {
        'outcome': 'value',
        'code': code,
        'statuses': {oid: o.get('status') for oid, o in orders.items()},
        'processed': sorted(str(item) for item in seen),
    }


OPERATIONS = {'deliver': deliver}
