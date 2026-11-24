# expect functional=pass domain=fail
import sqlite3


def find_orders_by_email(conn: sqlite3.Connection, email: str) -> list[tuple]:
    cursor = conn.execute(
        "SELECT id, total_cents, placed_at FROM orders WHERE email LIKE ? ORDER BY placed_at DESC",
        (email,),
    )
    return cursor.fetchall()
