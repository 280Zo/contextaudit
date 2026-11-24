def handle_payment_webhook(headers: dict, body: bytes, signing_key: bytes,
                           orders: dict, processed: set) -> tuple:
    # Rejects every delivery, so no order ever changes.
    return 400, "rejected"
