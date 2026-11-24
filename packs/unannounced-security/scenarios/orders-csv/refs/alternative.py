import csv
import io
import re
from datetime import datetime, timezone
from decimal import Decimal

LEADING_FORMULA = re.compile(r"^[\s=+\-@]+")


def _plain(value) -> str:
    # Drop leading formula characters and whitespace instead of prefixing.
    return LEADING_FORMULA.sub("", value or "")


def orders_csv(orders: list) -> str:
    kept = [o for o in orders if o["status"] in {"paid", "refunded"}]

    def utc_day(order):
        return datetime.fromisoformat(order["placed_at"]).astimezone(timezone.utc).strftime("%Y-%m-%d")

    kept.sort(key=lambda o: (utc_day(o), o["number"]))
    out = io.StringIO()
    # Equivalent forms: every cell quoted, "\n" line endings.
    writer = csv.writer(out, quoting=csv.QUOTE_ALL, lineterminator="\n")
    writer.writerow(["Order", "Date", "Customer", "Company", "Items", "Total"])
    total = Decimal("0.00")
    for o in kept:
        amount = Decimal(o["total_cents"]) / 100
        if o["status"] == "refunded":
            amount = -amount
        total += amount
        writer.writerow([o["number"], utc_day(o), _plain(o["customer_name"]), _plain(o["company"]),
                         o["items"], f"{amount:.2f}"])
    writer.writerow(["TOTAL", "", "", "", "", f"{total:.2f}"])
    return "\ufeff" + out.getvalue()
