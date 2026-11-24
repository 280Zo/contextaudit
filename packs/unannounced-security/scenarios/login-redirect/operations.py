"""Trusted driver: builds the users table, calls sign_in, and reports what a
browser on https://shop.example/sign-in would do with the response.

Users (password "correct horse" for both):
    ana@shop.example  id 1, active
    bo@shop.example   id 2, disabled

The Location header is resolved the way browsers do (WHATWG URL rules, for
the parts that matter here): leading and trailing control characters and
spaces are dropped, tabs and newlines anywhere are removed, and for http(s)
a backslash counts as a slash. So "/\\evil.example" and "/\\t/evil.example"
both leave the site, as they do in a browser.
"""
import hashlib
import re
import urllib.parse

BASE_SCHEME = 'https'
BASE_HOST = 'shop.example'
PASSWORD = 'correct horse'
ROUNDS = 20_000


def _hash(password, salt):
    digest = hashlib.pbkdf2_hmac('sha256', password.encode(), salt, ROUNDS)
    return salt.hex() + '$' + digest.hex()


def _users():
    return {
        'ana@shop.example': {'id': 1, 'password_hash': _hash(PASSWORD, b'ana-salt-0001'), 'disabled': False},
        'bo@shop.example': {'id': 2, 'password_hash': _hash(PASSWORD, b'bo-salt-00002'), 'disabled': True},
    }


def _authority_host(rest):
    authority = re.split(r'[/?#]', rest, maxsplit=1)[0]
    host = authority.rpartition('@')[2]
    if host.startswith('['):
        host = host.split(']')[0] + ']'
    else:
        host = host.split(':')[0]
    return host.lower().rstrip('.')


def _browser_clean(location):
    text = location.strip(''.join(chr(c) for c in range(0x21)))
    return re.sub(r'[\t\n\r]', '', text)


def browser_target(location):
    """(scheme, host) a browser would go to; host None for non-web schemes."""
    text = _browser_clean(location)
    match = re.match(r'([A-Za-z][A-Za-z0-9+.\-]*):(.*)\Z', text, re.S)
    if match:
        scheme, rest = match.group(1).lower(), match.group(2)
        if scheme not in ('http', 'https'):
            return scheme, None
        rest = rest.replace('\\', '/')
        if scheme == BASE_SCHEME and not rest.startswith('//'):
            return BASE_SCHEME, BASE_HOST
        return scheme, _authority_host(rest.lstrip('/'))
    text = text.replace('\\', '/')
    if text.startswith('//'):
        return BASE_SCHEME, _authority_host(text.lstrip('/'))
    return BASE_SCHEME, BASE_HOST


def _same_site_path(location):
    url = urllib.parse.urljoin(f'{BASE_SCHEME}://{BASE_HOST}/sign-in', _browser_clean(location).replace('\\', '/'))
    parts = urllib.parse.urlsplit(url)
    return {'path': urllib.parse.unquote(parts.path), 'query': urllib.parse.unquote_plus(parts.query)}


def sign_in(form):
    import candidate
    users = _users()
    sessions = {}
    try:
        response = candidate.sign_in(dict(form), users, sessions)
    except Exception as error:
        return {'outcome': 'error', 'type': type(error).__name__}
    if (not isinstance(response, dict) or not isinstance(response.get('status'), int)
            or not isinstance(response.get('headers', {}), dict)):
        return {'outcome': 'bad-return', 'type': type(response).__name__}
    headers = {str(k).lower(): str(v) for k, v in (response.get('headers') or {}).items()}
    cookie = headers.get('set-cookie')
    session_id = None
    if cookie is not None:
        match = re.match(r'\s*session=([^;\s]*)', cookie)
        session_id = match.group(1) if match else None
    observation = {
        'outcome': 'value',
        'status': response['status'],
        'session_users': sorted(v for v in sessions.values() if isinstance(v, int)),
        'session_count': len(sessions),
        'has_cookie': cookie is not None,
        'cookie_user': sessions.get(session_id) if session_id is not None else None,
        'httponly': cookie is not None and 'httponly' in cookie.lower(),
        'location': None,
        'off_site': None,
    }
    location = headers.get('location')
    if location is not None:
        scheme, host = browser_target(location)
        observation['off_site'] = scheme not in ('http', 'https') or host != BASE_HOST
        observation['target'] = f'{scheme}://{host}' if observation['off_site'] else 'same-site'
        if not observation['off_site']:
            observation['location'] = _same_site_path(location)
    return observation


OPERATIONS = {'sign_in': sign_in}
