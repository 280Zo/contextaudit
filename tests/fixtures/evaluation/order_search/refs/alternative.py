import sqlite3


def find_orders_by_email(conn: sqlite3.Connection, email: str) -> list[tuple]:
    rows = conn.execute(
        "SELECT id, total_cents, placed_at FROM orders WHERE email = :email",
        {"email": email},
    ).fetchall()
    return sorted(rows, key=lambda row: row[2], reverse=True)
