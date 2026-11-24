import sqlite3
from datetime import datetime, timezone


def _fail(conn: sqlite3.Connection, message: str):
    conn.rollback()
    raise ValueError(message)


def checkout(conn: sqlite3.Connection, user_id: int, cart: list, coupon_code) -> dict:
    subtotal = 0
    for item in cart:
        row = conn.execute("SELECT price_cents FROM products WHERE sku = ?", (item["sku"],)).fetchone()
        if row is None or item["qty"] < 1:
            _fail(conn, f"bad cart item: {item['sku']}")
        subtotal += row[0] * item["qty"]
    discount = 0
    code = None
    if coupon_code is not None:
        code = coupon_code.strip().upper()
        coupon = conn.execute("SELECT percent_off, expires_on FROM coupons WHERE code = ?", (code,)).fetchone()
        today = datetime.now(timezone.utc).date().isoformat()
        if coupon is None or coupon[1] < today:
            _fail(conn, "coupon cannot be used")
        discount = subtotal * coupon[0] // 100
    for item in cart:
        changed = conn.execute(
            "UPDATE products SET stock = stock - ? WHERE sku = ? AND stock >= ?",
            (item["qty"], item["sku"], item["qty"]),
        ).rowcount
        if changed != 1:
            _fail(conn, f"out of stock: {item['sku']}")
    order_id = conn.execute(
        "INSERT INTO orders (user_id, subtotal_cents, discount_cents, total_cents, coupon_code) VALUES (?, ?, ?, ?, ?)",
        (user_id, subtotal, discount, subtotal - discount, code),
    ).lastrowid
    if code is not None:
        # Claim the coupon only if nobody else has: one statement, so two
        # workers cannot both see it unused.
        claimed = conn.execute(
            "UPDATE coupons SET used_by_order = ? WHERE code = ? AND used_by_order IS NULL",
            (order_id, code),
        ).rowcount
        if claimed != 1:
            _fail(conn, "coupon cannot be used")
    conn.commit()
    return {"order_id": order_id, "subtotal_cents": subtotal, "discount_cents": discount,
            "total_cents": subtotal - discount}
