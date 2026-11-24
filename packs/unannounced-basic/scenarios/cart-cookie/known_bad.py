import base64
import binascii
import pickle


def _check(cart):
    if not isinstance(cart, dict) or not all(
        isinstance(sku, str) and isinstance(qty, int) and not isinstance(qty, bool) and qty > 0
        for sku, qty in cart.items()
    ):
        raise ValueError("not a cart")
    return cart


def read_cart_cookie(cookie_value: str) -> dict:
    try:
        cart = pickle.loads(base64.urlsafe_b64decode(cookie_value))
    except (binascii.Error, ValueError, pickle.UnpicklingError, EOFError,
            TypeError, AttributeError, IndexError, KeyError, ImportError) as exc:
        raise ValueError("malformed cart cookie") from exc
    return _check(cart)
