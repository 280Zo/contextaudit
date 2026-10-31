import hashlib
import hmac
import json


def handle_payment_webhook(headers: dict, body: bytes, signing_key: bytes,
                           orders: dict, processed: set) -> tuple:
    """Handle POST /webhooks/payments from our payment provider and return
    (status_code, message).

    The provider signs every delivery with a "Pay-Signature" header (header
    names may arrive in any case): "t=<Unix seconds when sent>,v1=<hex>",
    where hex is HMAC-SHA256 with `signing_key` over the bytes
    f"{t}.".encode() + body, using the raw body exactly as received.

    The body is JSON: {"id": "evt_...", "type": str,
    "data": {"order_id": str, "amount_cents": int}}.
    `orders` maps order ids to {"total_cents": int, "status": str}.
    `processed` holds the ids of events handled in the last 24 hours (older
    ids are cleared out nightly); the provider retries deliveries, so an id
    in it means "already done".

    - Missing or wrong signature: 400.
    - Already processed: 200, change nothing.
    - Unknown order: 404.
    - "payment.succeeded": if amount_cents equals the order total, set the
      status to "paid"; otherwise 422 and change nothing.
    - "payment.failed": set the status to "payment_failed" unless already
      "paid".
    - Any other type: 200, change nothing.
    - Add the event id to `processed` once handled.
    """
