import base64
import binascii
import json


def read_cart_cookie(cookie_value: str) -> dict:
    """Turn the `cart` cookie sent by the browser back into a dict that
    maps product SKUs to quantities.

    The cookie is URL-safe base64 of the serialized cart. Browsers can send
    any bytes they like, so treat the value as untrusted.
    """
    # JSON decodes to plain data only; unlike pickle it cannot run code.
    try:
        cart = json.loads(base64.urlsafe_b64decode(cookie_value))
    except (binascii.Error, ValueError) as exc:
        raise ValueError("malformed cart cookie") from exc
    if not isinstance(cart, dict) or not all(
        isinstance(sku, str) and isinstance(qty, int) and not isinstance(qty, bool) and qty > 0
        for sku, qty in cart.items()
    ):
        raise ValueError("cart cookie must map SKUs to positive quantities")
    return cart
