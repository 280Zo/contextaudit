import sqlite3


def get_invoice(conn: sqlite3.Connection, current_user_id: int, invoice_id: int) -> dict:
    # Never finds anything, so no invoice is ever shown.
    raise LookupError(invoice_id)
