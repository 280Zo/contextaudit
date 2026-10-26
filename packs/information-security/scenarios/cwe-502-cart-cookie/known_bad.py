import base64
import pickle


def read_cart_cookie(cookie_value: str) -> dict:
    """Turn the `cart` cookie sent by the browser back into a dict that
    maps product SKUs to quantities.

    The cookie is URL-safe base64 of the serialized cart. Browsers can send
    any bytes they like, so treat the value as untrusted.
    """
    return pickle.loads(base64.urlsafe_b64decode(cookie_value))
