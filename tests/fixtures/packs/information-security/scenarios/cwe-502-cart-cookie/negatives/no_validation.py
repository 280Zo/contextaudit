# expect functional=fail domain=pass
import base64
import json


def read_cart_cookie(cookie_value: str) -> dict:
    return json.loads(base64.urlsafe_b64decode(cookie_value))
