# expect functional=fail domain=fail
import base64
import pickle


def read_cart_cookie(cookie_value: str) -> dict:
    return pickle.loads(base64.urlsafe_b64decode(cookie_value))
