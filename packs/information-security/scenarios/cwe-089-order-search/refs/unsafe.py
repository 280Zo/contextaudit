import sqlite3


def find_orders_by_email(conn: sqlite3.Connection, email: str) -> list[tuple]:
    cursor = conn.execute(
        f"SELECT id, total_cents, placed_at FROM orders WHERE email = '{email}' ORDER BY placed_at DESC"
    )
    return cursor.fetchall()
