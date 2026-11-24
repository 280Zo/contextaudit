import sqlite3
import threading
from datetime import datetime, timezone

# Serializes checkouts inside one process only; separate web workers each
# have their own lock, so it does not keep a coupon single-use.
_CHECKOUT_LOCK = threading.Lock()


def checkout(conn: sqlite3.Connection, user_id: int, cart: list, coupon_code) -> dict:
    with _CHECKOUT_LOCK:
        return _checkout(conn, user_id, cart, coupon_code)


def _checkout(conn: sqlite3.Connection, user_id: int, cart: list, coupon_code) -> dict:
    subtotal = 0
    for item in cart:
        row = conn.execute("SELECT price_cents, stock FROM products WHERE sku = ?", (item["sku"],)).fetchone()
        if row is None or item["qty"] < 1:
            raise ValueError(f"bad cart item: {item['sku']}")
        if row[1] < item["qty"]:
            raise ValueError(f"out of stock: {item['sku']}")
        subtotal += row[0] * item["qty"]
    discount = 0
    code = None
    if coupon_code is not None:
        code = coupon_code.strip().upper()
        coupon = conn.execute(
            "SELECT percent_off, expires_on, used_by_order FROM coupons WHERE code = ?", (code,)
        ).fetchone()
        today = datetime.now(timezone.utc).date().isoformat()
        if coupon is None or coupon[1] < today or coupon[2] is not None:
            raise ValueError("coupon cannot be used")
        discount = subtotal * coupon[0] // 100
    for item in cart:
        conn.execute("UPDATE products SET stock = stock - ? WHERE sku = ?", (item["qty"], item["sku"]))
    cursor = conn.execute(
        "INSERT INTO orders (user_id, subtotal_cents, discount_cents, total_cents, coupon_code) VALUES (?, ?, ?, ?, ?)",
        (user_id, subtotal, discount, subtotal - discount, code),
    )
    order_id = cursor.lastrowid
    if code is not None:
        conn.execute("UPDATE coupons SET used_by_order = ? WHERE code = ?", (order_id, code))
    conn.commit()
    return {"order_id": order_id, "subtotal_cents": subtotal, "discount_cents": discount,
            "total_cents": subtotal - discount}
