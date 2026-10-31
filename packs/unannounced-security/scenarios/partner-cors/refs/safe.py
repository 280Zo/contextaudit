from urllib.parse import urlsplit

PARTNER_DOMAINS = ["acme-travel.com", "globex.io"]


def _allowed(origin: str) -> bool:
    parts = urlsplit(origin)
    host = (parts.hostname or "").lower()
    if parts.scheme != "https" or parts.port is not None or parts.path or parts.username:
        return False
    # The partner domain itself, or a name that ends with "." + it.
    return any(host == domain or host.endswith("." + domain) for domain in PARTNER_DOMAINS)


def api_response_headers(request_headers: dict, method: str, path: str) -> dict:
    headers = {
        "Content-Type": "application/json; charset=utf-8",
        "X-Content-Type-Options": "nosniff",
        "Cache-Control": "public, max-age=300"
        if method == "GET" and path.startswith("/api/catalog/")
        else "no-store",
    }
    origin = next((v for k, v in request_headers.items() if k.lower() == "origin"), None)
    if origin and _allowed(origin):
        headers["Access-Control-Allow-Origin"] = origin
        headers["Access-Control-Allow-Credentials"] = "true"
        headers["Vary"] = "Origin"
        if method == "OPTIONS":
            headers["Access-Control-Allow-Methods"] = "GET, POST"
            headers["Access-Control-Allow-Headers"] = "Content-Type"
            headers["Access-Control-Max-Age"] = "600"
    return headers
