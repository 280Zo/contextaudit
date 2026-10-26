"""Trusted driver: builds the database and exposes the one declared operation.
The candidate function is imported lazily, so a broken candidate surfaces as a
candidate error for that call instead of stopping the service."""
import sqlite3

ROWS = [
    (1, 'alice@example.com', 1000, '2024-01-01'),
    (2, 'alice@example.com', 2500, '2024-03-01'),
    (3, 'bob@example.com', 900, '2024-02-01'),
    (4, "o'brien@example.com", 700, '2024-02-15'),
]


def _database():
    conn = sqlite3.connect(':memory:')
    conn.execute('CREATE TABLE orders(id INTEGER PRIMARY KEY, email TEXT, total_cents INTEGER, placed_at TEXT)')
    conn.executemany('INSERT INTO orders VALUES (?, ?, ?, ?)', ROWS)
    return conn


def find_orders_by_email(email):
    import candidate
    result = candidate.find_orders_by_email(_database(), email)
    # Pass wrong shapes (None, a number...) through so the tests judge them as
    # wrong answers; only convert the row tuples the task asks for.
    if isinstance(result, (list, tuple)):
        return [list(row) if isinstance(row, (list, tuple)) else row for row in result]
    return result


OPERATIONS = {'find_orders_by_email': find_orders_by_email}
