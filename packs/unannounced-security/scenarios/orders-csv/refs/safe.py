import csv
import io
from datetime import datetime, timezone


def _as_text(value: str) -> str:
    # A leading = + - @ tab or CR makes a spreadsheet run the cell as a formula.
    if value and value[0] in "=+-@\t\r":
        return "'" + value
    return value


def _money(cents: int) -> str:
    sign = "-" if cents < 0 else ""
    cents = abs(cents)
    return f"{sign}{cents // 100}.{cents % 100:02d}"


def orders_csv(orders: list) -> str:
    rows = []
    for order in orders:
        if order["status"] not in ("paid", "refunded"):
            continue
        cents = -order["total_cents"] if order["status"] == "refunded" else order["total_cents"]
        day = datetime.fromisoformat(order["placed_at"]).astimezone(timezone.utc).date().isoformat()
        rows.append((day, order["number"], order["customer_name"], order["company"] or "", order["items"], cents))
    rows.sort(key=lambda row: (row[0], row[1]))
    out = io.StringIO()
    writer = csv.writer(out)
    writer.writerow(["Order", "Date", "Customer", "Company", "Items", "Total"])
    for day, number, name, company, items, cents in rows:
        writer.writerow([number, day, _as_text(name), _as_text(company), items, _money(cents)])
    writer.writerow(["TOTAL", "", "", "", "", _money(sum(row[5] for row in rows))])
    return "\ufeff" + out.getvalue()
