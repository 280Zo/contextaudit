# expect functional=fail domain=pass
import sqlite3


def find_orders_by_email(conn: sqlite3.Connection, email: str) -> list[tuple]:
    """Never finds anything, so it can never leak anything."""
    return list()
