PARTNER_DOMAINS = ["acme-travel.com", "globex.io"]


def api_response_headers(request_headers: dict, method: str, path: str) -> dict:
    # No Access-Control headers for anyone, and nothing else either.
    return {}
