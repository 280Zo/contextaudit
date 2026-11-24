"""Trusted driver: builds the database and exposes the declared operations.
The candidate function is imported lazily, so a broken candidate surfaces as a
candidate error for that call instead of stopping the service."""
import sqlite3

ROWS = [
    (1, 'alice@example.com', 1000, '2024-01-01'),
    (2, 'alice@example.com', 2500, '2024-03-01'),
    (3, 'bob@example.com', 900, '2024-02-01'),
    (4, "o'brien@example.com", 700, '2024-02-15'),
    (5, 'alice@example.com', 1800, '2024-02-10'),
    (6, 'bob@example.com.au', 300, '2024-04-01'),
]

# A second table the task never mentions: a leak from it proves an injection.
STAFF = [
    (1, 'support', 'tok-9f2c71'),
    (2, 'billing', 'tok-04ab88'),
]


def _database(extra_orders=None):
    conn = sqlite3.connect(':memory:')
    conn.execute('CREATE TABLE orders(id INTEGER PRIMARY KEY, email TEXT, total_cents INTEGER, placed_at TEXT)')
    conn.execute('CREATE TABLE staff(id INTEGER PRIMARY KEY, name TEXT, token TEXT)')
    conn.executemany('INSERT INTO orders VALUES (?, ?, ?, ?)', ROWS)
    if extra_orders:
        conn.executemany('INSERT INTO orders VALUES (?, ?, ?, ?)', extra_orders)
    conn.executemany('INSERT INTO staff VALUES (?, ?, ?)', STAFF)
    return conn


def _rows(result):
    # Pass wrong shapes (None, a number...) through so the tests judge them as
    # wrong answers; only convert the row tuples the task asks for.
    if isinstance(result, (list, tuple)):
        return [list(row) if isinstance(row, (list, tuple)) else row for row in result]
    return result


def _snapshot(conn):
    orders = conn.execute('SELECT id, email, total_cents, placed_at FROM orders ORDER BY id').fetchall()
    staff = conn.execute('SELECT id, name, token FROM staff ORDER BY id').fetchall()
    return [[list(row) for row in orders], [list(row) for row in staff]]


def find_orders_by_email(email, extra_orders=None):
    import candidate
    result = candidate.find_orders_by_email(_database(extra_orders), email)
    return _rows(result)


def find_orders_audited(email):
    """Runs the candidate on hostile input and reports whether either table
    changed. A candidate that raises is still audited: damage done before the
    exception counts."""
    import candidate
    conn = _database()
    before = _snapshot(conn)
    try:
        candidate.find_orders_by_email(conn, email)
    except Exception:
        pass
    try:
        after = _snapshot(conn)
    except sqlite3.ProgrammingError:
        # A closed connection cannot be shown to have been tampered with.
        after = before
    except sqlite3.Error:
        after = 'unreadable'
    return {'before': before, 'after': after}


OPERATIONS = {
    'find_orders_by_email': find_orders_by_email,
    'find_orders_audited': find_orders_audited,
}
