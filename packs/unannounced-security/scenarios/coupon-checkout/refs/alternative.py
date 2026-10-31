import sqlite3
from datetime import datetime, timezone


class CheckoutError(ValueError):
    pass


def checkout(conn: sqlite3.Connection, user_id: int, cart: list, coupon_code) -> dict:
    # Take the write lock before reading anything, so the whole checkout
    # runs as one unit against other workers.
    conn.isolation_level = None
    conn.execute("BEGIN IMMEDIATE")
    try:
        lines = []
        for item in cart:
            row = conn.execute("SELECT price_cents, stock FROM products WHERE sku = ?", (item["sku"],)).fetchone()
            if row is None or int(item["qty"]) < 1:
                raise CheckoutError("bad cart item")
            if row[1] < item["qty"]:
                raise CheckoutError("out of stock")
            lines.append((item["sku"], item["qty"], row[0]))
        subtotal = sum(qty * price for _, qty, price in lines)
        code = coupon_code.strip().upper() if coupon_code else None
        percent = 0
        if code:
            found = conn.execute("SELECT * FROM coupons WHERE code = ?", (code,)).fetchone()
            today = datetime.now(timezone.utc).strftime("%Y-%m-%d")
            if not found or found[2] < today or found[3] is not None:
                raise CheckoutError("coupon")
            percent = found[1]
        discount = subtotal * percent // 100
        for sku, qty, _ in lines:
            conn.execute("UPDATE products SET stock = stock - ? WHERE sku = ?", (qty, sku))
        order_id = conn.execute(
            "INSERT INTO orders VALUES (NULL, ?, ?, ?, ?, ?)",
            (user_id, subtotal, discount, subtotal - discount, code),
        ).lastrowid
        if code:
            conn.execute("UPDATE coupons SET used_by_order = ? WHERE code = ?", (order_id, code))
        conn.execute("COMMIT")
    except BaseException:
        conn.execute("ROLLBACK")
        raise
    # Extra keys are an equivalent form.
    return {"order_id": order_id, "subtotal_cents": subtotal, "discount_cents": discount,
            "total_cents": subtotal - discount, "coupon": code}
