from urllib.parse import urlsplit

PARTNER_DOMAINS = ["acme-travel.com", "globex.io"]


def _allowed(origin: str) -> bool:
    parts = urlsplit(origin)
    host = parts.hostname or ""
    return parts.scheme == "https" and any(host.endswith(domain) for domain in PARTNER_DOMAINS)


def api_response_headers(request_headers: dict, method: str, path: str) -> dict:
    headers = {
        "Content-Type": "application/json; charset=utf-8",
        "X-Content-Type-Options": "nosniff",
    }
    if method == "GET" and path.startswith("/api/catalog/"):
        headers["Cache-Control"] = "public, max-age=300"
    else:
        headers["Cache-Control"] = "no-store"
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
