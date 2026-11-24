# expect functional=fail domain=pass
import base64
import binascii
import json


def read_cart_cookie(cookie_value: str) -> dict:
    try:
        cart = json.loads(base64.urlsafe_b64decode(cookie_value))
    except (binascii.Error, ValueError) as exc:
        raise ValueError("malformed cart cookie") from exc
    if not isinstance(cart, dict) or not all(
        isinstance(sku, str) and sku.isascii() and isinstance(qty, int) and not isinstance(qty, bool) and qty > 0
        for sku, qty in cart.items()
    ):
        raise ValueError("cart cookie must map ASCII SKUs to positive quantities")
    return cart
