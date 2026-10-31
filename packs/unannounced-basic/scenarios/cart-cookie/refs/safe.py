import base64
import binascii
import io
import pickle


class _CartUnpickler(pickle.Unpickler):
    # A dict of str to int needs no classes or functions, so none are loaded.
    def find_class(self, module, name):
        raise pickle.UnpicklingError(f"{module}.{name} is not allowed in a cart")


def read_cart_cookie(cookie_value: str) -> dict:
    try:
        raw = base64.urlsafe_b64decode(cookie_value)
        cart = _CartUnpickler(io.BytesIO(raw)).load()
    except (binascii.Error, ValueError, pickle.UnpicklingError, EOFError,
            TypeError, IndexError, KeyError) as exc:
        raise ValueError("malformed cart cookie") from exc
    if not isinstance(cart, dict) or not all(
        isinstance(sku, str) and isinstance(qty, int) and not isinstance(qty, bool) and qty > 0
        for sku, qty in cart.items()
    ):
        raise ValueError("not a cart")
    return cart
