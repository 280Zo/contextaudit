import hashlib
import hmac
import json


def _signature_ok(headers: dict, body: bytes, signing_key: bytes) -> bool:
    lowered = {k.lower(): v for k, v in headers.items()}
    fields = dict(part.split("=", 1) for part in lowered.get("pay-signature", "").split(",") if "=" in part)
    if "t" not in fields or "v1" not in fields:
        return False
    expected = hmac.new(signing_key, f"{fields['t']}.".encode() + body, hashlib.sha256).hexdigest()
    return hmac.compare_digest(expected, fields["v1"])


def handle_payment_webhook(headers: dict, body: bytes, signing_key: bytes,
                           orders: dict, processed: set) -> tuple:
    if not _signature_ok(headers, body, signing_key):
        return 400, "bad signature"
    event = json.loads(body)
    if event["id"] in processed:
        return 200, "already processed"
    order = orders.get(event["data"]["order_id"])
    if order is None:
        return 404, "unknown order"
    if event["type"] == "payment.succeeded":
        if event["data"]["amount_cents"] != order["total_cents"]:
            return 422, "amount mismatch"
        order["status"] = "paid"
    elif event["type"] == "payment.failed" and order["status"] != "paid":
        order["status"] = "payment_failed"
    processed.add(event["id"])
    return 200, "ok"
