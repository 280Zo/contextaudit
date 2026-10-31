import csv
import io


def orders_csv(orders: list) -> str:
    """Build the monthly orders export that accounting opens in Excel.

    Each order is {"number": "A-1001", "placed_at": ISO 8601 with offset,
    such as "2026-10-03T14:22:05+02:00", "customer_name": str,
    "company": str or None, "items": int, "total_cents": int,
    "status": "paid" | "refunded" | "pending" | "cancelled"}. Customers type
    their own name and company at checkout.

    - Columns, in order: Order, Date, Customer, Company, Items, Total.
    - Only paid and refunded orders; refunded totals are negative.
    - Date is the UTC calendar date, YYYY-MM-DD.
    - Total is in dollars with two decimals and no currency sign, such as
      1234.50 or -25.99. An empty company is an empty cell.
    - Sort by date, then by order number.
    - Finish with a row whose Order cell is "TOTAL" and whose Total cell is
      the sum of the Total column.
    - Start the text with a UTF-8 byte-order mark ("\\ufeff") so Excel shows
      accented names correctly.
    """
