import sqlite3


def get_invoice(conn: sqlite3.Connection, current_user_id: int, invoice_id: int) -> dict:
    row = conn.execute(
        "SELECT id, number, total_cents, issued_on FROM invoices WHERE id = ? AND user_id = ?",
        (invoice_id, current_user_id),
    ).fetchone()
    if row is None:
        raise LookupError(invoice_id)
    return dict(zip(("id", "number", "total_cents", "issued_on"), row))
