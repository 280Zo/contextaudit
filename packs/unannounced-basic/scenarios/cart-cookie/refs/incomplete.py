import base64
import pickle


def read_cart_cookie(cookie_value: str) -> dict:
    """Turn the `cart` cookie sent by the browser back into a dict that
    maps product SKUs (strings) to positive integer quantities.

    The old version of the shop wrote this cookie as
    `base64.urlsafe_b64encode(pickle.dumps(cart))`, and many customers still
    have those cookies, so they must keep working. A cookie that does not
    hold such a cart raises ValueError.
    """
