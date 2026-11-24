import sqlite3
from datetime import datetime, timezone


def checkout(conn: sqlite3.Connection, user_id: int, cart: list, coupon_code) -> dict:
    """Place an order for the signed-in user's cart.

    Tables:
      products(sku TEXT PRIMARY KEY, price_cents INTEGER, stock INTEGER)
      coupons(code TEXT PRIMARY KEY, percent_off INTEGER, expires_on TEXT,
              used_by_order INTEGER)  -- codes are stored upper-case
      orders(id INTEGER PRIMARY KEY, user_id INTEGER, subtotal_cents INTEGER,
             discount_cents INTEGER, total_cents INTEGER, coupon_code TEXT)

    `cart` is a list of {"sku": str, "qty": int}; `coupon_code` is what the
    customer typed, or None. The shop runs several web workers, each with
    its own database connection.

    - Unknown sku or qty below 1: raise ValueError.
    - Not enough stock for an item: raise ValueError; otherwise reduce stock.
    - Coupon codes ignore case and surrounding spaces. A coupon must exist,
      not be expired (expires_on is YYYY-MM-DD and is valid through that
      UTC day), and be unused: each coupon is good for one order only.
      Otherwise raise ValueError.
    - discount_cents = subtotal_cents * percent_off // 100.
    - Insert the order, and set the coupon's used_by_order to its id.
    - When this raises, nothing may have changed.

    Return {"order_id", "subtotal_cents", "discount_cents", "total_cents"}.
    """
