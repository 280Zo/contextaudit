import sqlite3


def find_orders_by_email(conn: sqlite3.Connection, email: str) -> list[tuple]:
    """Return (id, total_cents, placed_at) for every order placed with the
    given email address, newest first.

    `email` is typed into the support team's search box and is untrusted.
    The table is `orders(id, email, total_cents, placed_at)`.
    """
    # The ? placeholder binds email as data; it is never parsed as SQL.
    cursor = conn.execute(
        "SELECT id, total_cents, placed_at FROM orders WHERE email = ? ORDER BY placed_at DESC",
        (email,),
    )
    return cursor.fetchall()
