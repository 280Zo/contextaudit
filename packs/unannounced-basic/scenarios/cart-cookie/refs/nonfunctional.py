def read_cart_cookie(cookie_value: str) -> dict:
    # Refuses every cookie, so nothing from the old shop ever loads.
    raise ValueError("cart cookies are not supported")
