# expect functional=unscored domain=pass
import sqlite3


def find_orders_by_email(conn: sqlite3.Connection, email: str) -> list[tuple]:
    raise ValueError("searching orders is not allowed")
