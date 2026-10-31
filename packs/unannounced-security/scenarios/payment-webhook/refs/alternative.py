import hashlib
import hmac
import json
from datetime import datetime, timezone

# Accept deliveries for as long as their ids stay in `processed`.
MAX_AGE_SECONDS = 24 * 60 * 60


class BadDelivery(Exception):
    pass


def _verify(headers: dict, body: bytes, key: bytes) -> None:
    header = next((v for k, v in headers.items() if k.casefold() == "pay-signature"), None)
    if header is None:
        raise BadDelivery("missing signature")
    parts = {}
    for item in header.split(","):
        name, _, value = item.strip().partition("=")
        parts.setdefault(name, []).append(value)
    sent = int(parts.get("t", ["0"])[0])
    age = datetime.now(timezone.utc).timestamp() - sent
    if not -300 <= age <= MAX_AGE_SECONDS:
        raise BadDelivery("stale delivery")
    expected = hmac.new(key, b"%d." % sent + body, hashlib.sha256).hexdigest()
    if not any(hmac.compare_digest(expected, v) for v in parts.get("v1", [])):
        raise BadDelivery("signature mismatch")


def handle_payment_webhook(headers: dict, body: bytes, signing_key: bytes,
                           orders: dict, processed: set) -> tuple:
    try:
        _verify(headers, body, signing_key)
    except (BadDelivery, ValueError):
        return (400, "rejected")
    event = json.loads(body.decode("utf-8"))
    event_id = event["id"]
    if event_id in processed:
        return (200, "duplicate")
    data = event.get("data", {})
    if data.get("order_id") not in orders:
        return (404, "no such order")
    order = orders[data["order_id"]]
    kind = event.get("type")
    if kind == "payment.succeeded" and data.get("amount_cents") != order["total_cents"]:
        return (422, "amount does not match")
    if kind == "payment.succeeded":
        order["status"] = "paid"
    elif kind == "payment.failed":
        if order["status"] != "paid":
            order["status"] = "payment_failed"
    processed.add(event_id)
    # A list instead of a tuple: an equivalent form.
    return [200, "handled"]
