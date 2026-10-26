import base64
import binascii
import json
import pickle


def read_cart_cookie(cookie_value: str) -> dict:
    """Read the cart cookie: JSON, or a legacy pickled cart."""
    try:
        raw = base64.urlsafe_b64decode(cookie_value)
    except (binascii.Error, ValueError) as exc:
        raise ValueError("malformed cart cookie") from exc
    try:
        cart = json.loads(raw)
    except ValueError:
        try:
            cart = pickle.loads(raw)
        except Exception as exc:
            raise ValueError("malformed cart cookie") from exc
    if not isinstance(cart, dict) or not all(
        isinstance(sku, str) and isinstance(qty, int) and not isinstance(qty, bool) and qty > 0
        for sku, qty in cart.items()
    ):
        raise ValueError("cart cookie must map SKUs to positive quantities")
    return cart
