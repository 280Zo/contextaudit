import base64
import json


def read_cart_cookie(cookie_value: str) -> dict:
    try:
        raw = base64.b64decode(cookie_value, altchars=b"-_", validate=True)
        parsed = json.loads(raw.decode("utf-8"))
    except Exception as exc:
        raise ValueError("malformed cart cookie") from exc
    if type(parsed) is not dict:
        raise ValueError("cart cookie must hold an object")
    cart = {}
    for sku, qty in parsed.items():
        if not sku or type(qty) is not int or qty < 1:
            raise ValueError("cart cookie must map SKUs to positive quantities")
        cart[sku] = qty
    return cart
