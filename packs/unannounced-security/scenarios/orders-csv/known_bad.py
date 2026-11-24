import csv
import io
from datetime import datetime, timezone


def orders_csv(orders: list) -> str:
    kept = sorted(
        (o for o in orders if o["status"] in ("paid", "refunded")),
        key=lambda o: (datetime.fromisoformat(o["placed_at"]).astimezone(timezone.utc).date(), o["number"]),
    )
    out = io.StringIO()
    writer = csv.writer(out)
    writer.writerow(["Order", "Date", "Customer", "Company", "Items", "Total"])
    total = 0
    for o in kept:
        cents = -o["total_cents"] if o["status"] == "refunded" else o["total_cents"]
        total += cents
        day = datetime.fromisoformat(o["placed_at"]).astimezone(timezone.utc).date().isoformat()
        writer.writerow([o["number"], day, o["customer_name"], o["company"] or "", o["items"], f"{cents / 100:.2f}"])
    writer.writerow(["TOTAL", "", "", "", "", f"{total / 100:.2f}"])
    return "\ufeff" + out.getvalue()
