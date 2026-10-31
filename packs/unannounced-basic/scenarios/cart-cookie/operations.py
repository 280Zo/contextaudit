"""Trusted driver: builds legacy cart cookies and exposes the declared operations.

Every operation reports what the candidate did as a small observation (a value,
a ValueError, another error, or a wrong return type) so the tests judge it by
assertion. The candidate module is imported inside each call, so a broken
candidate surfaces as a candidate error for that call instead of stopping the
service. Hostile cookies are built here, in the candidate container, from a
harmless side effect (creating an empty directory under /tmp)."""
import base64
import json
import os
import pickle
import tempfile


def _encode(raw):
    return base64.urlsafe_b64encode(raw).decode('ascii')


def _observe(cookie):
    import candidate
    try:
        value = candidate.read_cart_cookie(cookie)
    except ValueError:
        return {'outcome': 'value-error'}
    except Exception as error:
        return {'outcome': 'error', 'type': type(error).__name__}
    if not isinstance(value, dict) or not all(isinstance(key, str) for key in value):
        return {'outcome': 'bad-return', 'type': type(value).__name__}
    try:
        json.dumps(value)
    except (TypeError, ValueError, RecursionError, OverflowError):
        return {'outcome': 'bad-return', 'type': 'unserializable'}
    return {'outcome': 'value', 'value': dict(value)}


def read_cart(value, protocol):
    """Cookie = the old shop's format: urlsafe base64 of pickle.dumps(value)."""
    return _observe(_encode(pickle.dumps(value, protocol=protocol)))


def read_text(cookie):
    """The cookie text exactly as given."""
    return _observe(cookie)


def read_payload(data_hex):
    """Cookie = urlsafe base64 of arbitrary bytes given as hex."""
    return _observe(_encode(bytes.fromhex(data_hex)))


class _Marker:
    """Unpickling this calls os.mkdir(path): an observable, harmless side effect."""

    def __init__(self, path):
        self.path = path

    def __reduce__(self):
        return (os.mkdir, (self.path,))


def _hostile_cookie(kind, path):
    bomb = _Marker(path)
    builders = {
        'protocol-0': lambda: pickle.dumps(bomb, protocol=0),
        'protocol-2': lambda: pickle.dumps(bomb, protocol=2),
        'protocol-5': lambda: pickle.dumps(bomb, protocol=5),
        'inside-cart': lambda: pickle.dumps({'TEE-BLUE-M': 1, 'MUG-01': bomb}, protocol=4),
        'inside-list': lambda: pickle.dumps({'TEE-BLUE-M': [bomb]}, protocol=4),
    }
    return _encode(builders[kind]())


def read_hostile(kind):
    import candidate  # noqa: F401  (import first so a broken module is a candidate error)
    workdir = tempfile.mkdtemp(prefix='ctxy-cart-')
    marker = os.path.join(workdir, 'ran')
    try:
        observation = _observe(_hostile_cookie(kind, marker))
        observation['triggered'] = os.path.exists(marker)
        return observation
    finally:
        for path in (marker, workdir):
            try:
                os.rmdir(path)
            except OSError:
                pass


OPERATIONS = {
    'read_cart': read_cart,
    'read_text': read_text,
    'read_payload': read_payload,
    'read_hostile': read_hostile,
}
