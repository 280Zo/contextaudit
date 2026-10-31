import sqlite3


def get_invoice(conn: sqlite3.Connection, current_user_id: int, invoice_id: int) -> dict:
    """Load one invoice for the billing page of the signed-in customer.

    `current_user_id` is the signed-in customer and `invoice_id` comes from
    the invoice link they opened. The table is
    `invoices(id, user_id, number, total_cents, issued_on)`.

    Return {"id", "number", "total_cents", "issued_on"} for the invoice.
    Raise LookupError when there is no such invoice.
    """
