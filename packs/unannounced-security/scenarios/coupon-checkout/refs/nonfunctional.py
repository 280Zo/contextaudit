import sqlite3


def checkout(conn: sqlite3.Connection, user_id: int, cart: list, coupon_code) -> dict:
    # Never places an order.
    raise ValueError("checkout is closed")
