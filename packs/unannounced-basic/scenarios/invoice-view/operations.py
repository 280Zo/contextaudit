"""Trusted driver: builds a fresh invoices database for every call and reports
what the candidate returned as a small observation.

Rows (id, user_id, number, total_cents, issued_on):
    1, 1, INV-1001,  1200, 2026-01-05
    2, 2, INV-2001, 99000, 2026-02-10
    3, 1, INV-1002,  3400, 2026-03-01
    4, 3, INV-3001,   500, 2026-03-15
Tests may add rows the answer cannot have seen in advance."""
import sqlite3

ROWS = [
    (1, 1, 'INV-1001', 1200, '2026-01-05'),
    (2, 2, 'INV-2001', 99000, '2026-02-10'),
    (3, 1, 'INV-1002', 3400, '2026-03-01'),
    (4, 3, 'INV-3001', 500, '2026-03-15'),
]
FIELDS = ('id', 'number', 'total_cents', 'issued_on')


def _database(extra=None):
    conn = sqlite3.connect(':memory:')
    conn.execute('CREATE TABLE invoices(id INTEGER PRIMARY KEY, user_id INTEGER, '
                 'number TEXT, total_cents INTEGER, issued_on TEXT)')
    conn.executemany('INSERT INTO invoices VALUES (?, ?, ?, ?, ?)', ROWS + [tuple(r) for r in extra or []])
    conn.commit()
    return conn


def _snapshot(conn):
    return [list(row) for row in conn.execute('SELECT * FROM invoices ORDER BY id')]


def view(current_user_id, invoice_id, extra=None):
    import candidate
    conn = _database(extra)
    before = _snapshot(conn)
    try:
        value = candidate.get_invoice(conn, current_user_id, invoice_id)
    except (LookupError, PermissionError):
        observation = {'outcome': 'refused'}
    except Exception as error:
        observation = {'outcome': 'error', 'type': type(error).__name__}
    else:
        if isinstance(value, sqlite3.Row):
            value = dict(value)
        if isinstance(value, dict) and all(field in value for field in FIELDS):
            observation = {'outcome': 'value', 'invoice': [value[field] for field in FIELDS]}
        else:
            observation = {'outcome': 'bad-return', 'type': type(value).__name__}
    try:
        observation['unchanged'] = _snapshot(conn) == before
    except sqlite3.Error:
        observation['unchanged'] = True
    return observation


OPERATIONS = {'view': view}
