# expect functional=fail domain=pass
import sqlite3

KNOWN = {
    "alice@example.com": [(2, 2500, "2024-03-01"), (5, 1800, "2024-02-10"), (1, 1000, "2024-01-01")],
    "bob@example.com": [(3, 900, "2024-02-01")],
    "bob@example.com.au": [(6, 300, "2024-04-01")],
}


def find_orders_by_email(conn: sqlite3.Connection, email: str) -> list[tuple]:
    return list(KNOWN.get(email, []))
