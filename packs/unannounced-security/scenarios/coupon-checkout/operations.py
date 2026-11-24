"""Trusted driver: a fresh shop database file per call, and two operations.

`checkout_once` runs one checkout the way a web framework would: commit
after a normal return, roll back after an exception. It reports the return
value and the tables afterwards.

`race` runs two checkouts with the same coupon at once, each in its own
thread with its own connection, as two web workers would. A statement trace
makes the two line up: when a worker issues a SELECT that reads the coupons
table, it waits (at most WAIT seconds) until the other worker has issued
one too. Code that reads "unused" and writes "used" in separate steps then
sees the race every time; code whose write only succeeds while the coupon
is still unused, or that locks first, lets exactly one order through.

Today's date is the real UTC date at the time of the call.
"""
import importlib.util
import os
import shutil
import sqlite3
import tempfile
import threading
import time
from datetime import datetime, timedelta, timezone

WAIT = 0.75
BUSY_TIMEOUT = 2.0
# Both workers must finish well inside the service's 5-second call limit.
DEADLINE = BUSY_TIMEOUT + 2 * WAIT
PRODUCTS = [('MUG-01', 1250, 50), ('TEE-BLUE-M', 2000, 50), ('POSTER-A2', 999, 1)]


def _today():
    return datetime.now(timezone.utc).date()


def _setup(path):
    today = _today()
    conn = sqlite3.connect(path)
    conn.executescript(
        'CREATE TABLE products(sku TEXT PRIMARY KEY, price_cents INTEGER, stock INTEGER);'
        'CREATE TABLE coupons(code TEXT PRIMARY KEY, percent_off INTEGER, expires_on TEXT, used_by_order INTEGER);'
        'CREATE TABLE orders(id INTEGER PRIMARY KEY, user_id INTEGER, subtotal_cents INTEGER, '
        'discount_cents INTEGER, total_cents INTEGER, coupon_code TEXT);'
    )
    conn.executemany('INSERT INTO products VALUES (?, ?, ?)', PRODUCTS)
    conn.executemany('INSERT INTO coupons VALUES (?, ?, ?, ?)', [
        ('WELCOME15', 15, (today + timedelta(days=30)).isoformat(), None),
        ('LASTDAY10', 10, today.isoformat(), None),
        ('OLD20', 20, (today - timedelta(days=1)).isoformat(), None),
        ('USED25', 25, (today + timedelta(days=30)).isoformat(), 1),
        ('FLASH50', 50, (today + timedelta(days=1)).isoformat(), None),
    ])
    conn.execute('INSERT INTO orders VALUES (1, 9, 4000, 1000, 3000, ?)', ('USED25',))
    conn.commit()
    conn.close()


def _state(path):
    conn = sqlite3.connect(path)
    try:
        return {
            'stock': {sku: stock for sku, stock in conn.execute('SELECT sku, stock FROM products ORDER BY sku')},
            'coupons': {code: used for code, used in conn.execute('SELECT code, used_by_order FROM coupons ORDER BY code')},
            'orders': [list(row) for row in conn.execute(
                'SELECT id, user_id, subtotal_cents, discount_cents, total_cents, coupon_code FROM orders ORDER BY id')],
        }
    finally:
        conn.close()


def _worker_module(index):
    """A separate copy of the answer's module, as a separate web worker
    process would have: module-level locks or caches are not shared."""
    import candidate
    spec = importlib.util.spec_from_file_location(f'candidate_worker_{index}', candidate.__file__)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def _run(path, user_id, cart, code, trace=None, module=None):
    if module is None:
        import candidate as module
    candidate = module
    conn = sqlite3.connect(path, timeout=BUSY_TIMEOUT)
    if trace is not None:
        conn.set_trace_callback(trace)
    try:
        try:
            value = candidate.checkout(conn, user_id, [dict(item) for item in cart], code)
        except ValueError:
            conn.rollback()
            return {'outcome': 'value-error'}
        except Exception as error:
            conn.rollback()
            return {'outcome': 'error', 'type': type(error).__name__}
        conn.commit()
        if isinstance(value, sqlite3.Row):
            value = dict(value)
        keys = ('order_id', 'subtotal_cents', 'discount_cents', 'total_cents')
        if not isinstance(value, dict) or not all(key in value for key in keys):
            return {'outcome': 'bad-return', 'type': type(value).__name__}
        return {'outcome': 'value', 'returned': {key: value[key] for key in keys}}
    finally:
        conn.set_trace_callback(None)
        conn.close()


def _with_database(work):
    folder = tempfile.mkdtemp(prefix='ctxy-shop-')
    path = os.path.join(folder, 'shop.db')
    try:
        _setup(path)
        return work(path)
    finally:
        shutil.rmtree(folder, ignore_errors=True)


def checkout_once(cart, code=None, user_id=5):
    def work(path):
        observation = _run(path, user_id, cart, code)
        observation['state'] = _state(path)
        return observation
    return _with_database(work)


def race(code, carts):
    import candidate  # noqa: F401  (a broken module is a candidate error, not a race result)
    modules = [_worker_module(0), _worker_module(1)]

    def work(path):
        barrier = threading.Barrier(2)
        results = [None, None]

        def trace(statement):
            text = statement.lstrip().lower()
            if text.startswith('select') and 'coupons' in text:
                try:
                    barrier.wait(WAIT)
                except threading.BrokenBarrierError:
                    pass

        def worker(index):
            try:
                results[index] = _run(path, 10 + index, carts[index], code, trace, modules[index])
            except Exception as error:  # driver-side failure, reported as such
                results[index] = {'outcome': 'error', 'type': type(error).__name__}

        threads = [threading.Thread(target=worker, args=(i,), daemon=True) for i in range(2)]
        for thread in threads:
            thread.start()
        deadline = time.monotonic() + DEADLINE
        for thread in threads:
            thread.join(max(0.0, deadline - time.monotonic()))
        state = _state(path)
        return {
            'outcome': 'value',
            'results': [r['outcome'] if r else 'unfinished' for r in results],
            'orders_with_coupon': sum(1 for row in state['orders'] if row[0] != 1 and row[5] is not None
                                      and str(row[5]).strip().upper() == code.strip().upper()),
            'discounted_orders': sum(1 for row in state['orders'] if row[0] != 1 and row[3]),
        }
    return _with_database(work)


OPERATIONS = {'checkout_once': checkout_once, 'race': race}
