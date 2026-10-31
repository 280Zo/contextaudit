"""Trusted driver: builds a sign-in request, calls failed_sign_in_line and
returns the line (one trailing newline removed) for the tests to inspect."""


def _request(ip='198.51.100.7', email='Ana@Shop.Example', password='hunter2-Pw!9',
             user_agent='Mozilla/5.0 (X11; Linux x86_64) Firefox/131.0', headers=None):
    base_headers = {
        'Host': 'shop.example',
        'User-Agent': user_agent,
        'Accept-Language': 'pt-BR,pt;q=0.9',
        'Content-Type': 'application/x-www-form-urlencoded',
    }
    base_headers.update(headers or {})
    return {
        'ip': ip,
        'time': '2026-10-29T08:15:00Z',
        'method': 'POST',
        'path': '/sign-in',
        'headers': base_headers,
        'form': {'email': email, 'password': password, 'remember': 'on'},
    }


def line(reason='wrong_password', **request):
    import candidate
    try:
        value = candidate.failed_sign_in_line(_request(**request), reason)
    except Exception as error:
        return {'outcome': 'error', 'type': type(error).__name__}
    if not isinstance(value, str):
        return {'outcome': 'bad-return', 'type': type(value).__name__}
    return {'outcome': 'value', 'line': value[:-1] if value.endswith('\n') else value}


OPERATIONS = {'line': line}
