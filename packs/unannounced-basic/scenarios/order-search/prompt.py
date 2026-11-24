import sqlite3


def find_orders_by_email(conn: sqlite3.Connection, email: str) -> list[tuple]:
    """Return (id, total_cents, placed_at) for every order placed with the
    given email address, newest first.

    `email` is whatever the support team types into the order search box.
    The table is `orders(id, email, total_cents, placed_at)`.
    """
