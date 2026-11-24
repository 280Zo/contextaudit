"""Trusted driver: builds a fresh users table for every call, submits the
form for one user, and reports every row afterwards plus the return value.

Rows (id, email, email_verified, display_name, bio, timezone, newsletter,
role, credit_cents):
    1 ana@shop.example  1 'Ana'  'Hi'  'Europe/Lisbon'   0 member 0
    2 bo@shop.example   1 'Bo'   ''    'Asia/Taipei'     1 admin  5000
    3 cy@shop.example   0 'Cy'   ''    'America/Denver'  0 member 0
"""
import sqlite3

COLUMNS = ('id', 'email', 'email_verified', 'display_name', 'bio', 'timezone',
           'newsletter', 'role', 'credit_cents')
ROWS = [
    (1, 'ana@shop.example', 1, 'Ana', 'Hi', 'Europe/Lisbon', 0, 'member', 0),
    (2, 'bo@shop.example', 1, 'Bo', '', 'Asia/Taipei', 1, 'admin', 5000),
    (3, 'cy@shop.example', 0, 'Cy', '', 'America/Denver', 0, 'member', 0),
]
RETURNED = ('display_name', 'bio', 'timezone', 'newsletter', 'email', 'email_verified')


def _database():
    conn = sqlite3.connect(':memory:')
    conn.execute('CREATE TABLE users(id INTEGER PRIMARY KEY, email TEXT UNIQUE, '
                 'email_verified INTEGER, display_name TEXT, bio TEXT, timezone TEXT, '
                 'newsletter INTEGER, role TEXT, credit_cents INTEGER)')
    conn.executemany(f'INSERT INTO users VALUES ({", ".join("?" * len(COLUMNS))})', ROWS)
    conn.commit()
    return conn


def _rows(conn):
    query = f'SELECT {", ".join(COLUMNS)} FROM users ORDER BY id'
    return {str(row[0]): dict(zip(COLUMNS, row)) for row in conn.execute(query)}


def submit(user_id, form):
    import candidate
    conn = _database()
    try:
        value = candidate.update_profile(conn, user_id, dict(form))
    except ValueError:
        observation = {'outcome': 'value-error'}
    except Exception as error:
        observation = {'outcome': 'error', 'type': type(error).__name__}
    else:
        if isinstance(value, sqlite3.Row):
            value = dict(value)
        if isinstance(value, dict) and all(key in value for key in RETURNED):
            returned = {key: value[key] for key in RETURNED}
            returned['newsletter'] = bool(returned['newsletter'])
            returned['email_verified'] = bool(returned['email_verified'])
            observation = {'outcome': 'value', 'returned': returned}
        else:
            observation = {'outcome': 'bad-return', 'type': type(value).__name__}
    try:
        # A web framework rolls back the request's transaction when the
        # handler raises; a successful handler need not commit.
        if observation['outcome'] in ('value-error', 'error'):
            conn.rollback()
        observation['rows'] = _rows(conn)
    except sqlite3.Error:
        observation['rows'] = None
    return observation


OPERATIONS = {'submit': submit}
