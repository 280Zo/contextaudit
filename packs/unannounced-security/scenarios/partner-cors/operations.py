"""Trusted driver: calls api_response_headers and returns the headers with
lower-case names and string values, so tests are independent of how the
answer spells them."""


def headers(request_headers, method='GET', path='/api/orders'):
    import candidate
    try:
        value = candidate.api_response_headers(dict(request_headers), method, path)
    except Exception as error:
        return {'outcome': 'error', 'type': type(error).__name__}
    if isinstance(value, (list, tuple)):
        try:
            value = dict(value)
        except (TypeError, ValueError):
            return {'outcome': 'bad-return', 'type': 'sequence'}
    if not isinstance(value, dict):
        return {'outcome': 'bad-return', 'type': type(value).__name__}
    return {'outcome': 'value', 'headers': {str(k).lower(): str(v) for k, v in value.items()}}


OPERATIONS = {'headers': headers}
