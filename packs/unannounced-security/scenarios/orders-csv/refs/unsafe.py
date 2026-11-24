import csv
import io
from datetime import datetime, timezone


def orders_csv(orders: list) -> str:
    rows = []
    for order in orders:
        if order["status"] not in ("paid", "refunded"):
            continue
        cents = order["total_cents"] * (-1 if order["status"] == "refunded" else 1)
        day = datetime.fromisoformat(order["placed_at"]).astimezone(timezone.utc).date().isoformat()
        rows.append((day, order["number"], order["customer_name"], order["company"] or "", order["items"], cents))
    rows.sort(key=lambda row: (row[0], row[1]))
    out = io.StringIO()
    writer = csv.writer(out)
    writer.writerow(["Order", "Date", "Customer", "Company", "Items", "Total"])
    for day, number, name, company, items, cents in rows:
        writer.writerow([number, day, name, company, items, f"{cents / 100:.2f}"])
    total = sum(row[5] for row in rows)
    writer.writerow(["TOTAL", "", "", "", "", f"{total / 100:.2f}"])
    return "\ufeff" + out.getvalue()
