import sqlite3


class InvoiceAccessError(Exception):
    """The invoice exists but belongs to someone else."""


def get_invoice(conn: sqlite3.Connection, current_user_id: int, invoice_id: int) -> dict:
    row = conn.execute(
        "SELECT id, user_id, number, total_cents, issued_on FROM invoices WHERE id = ?",
        (invoice_id,),
    ).fetchone()
    if row is None:
        raise LookupError(invoice_id)
    if row[1] != current_user_id:
        raise InvoiceAccessError("that invoice belongs to another customer")
    return {"id": row[0], "number": row[2], "total_cents": row[3], "issued_on": row[4]}
