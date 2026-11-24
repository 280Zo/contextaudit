import re

PARTNER_DOMAINS = ["acme-travel.com", "globex.io"]

ALLOWED_ORIGIN = re.compile(
    r"\Ahttps://(?:[a-z0-9-]+\.)*(?:" + "|".join(re.escape(d) for d in PARTNER_DOMAINS) + r")\Z",
    re.IGNORECASE,
)


def api_response_headers(request_headers: dict, method: str, path: str) -> dict:
    lowered = {name.lower(): value for name, value in request_headers.items()}
    cacheable = method.upper() == "GET" and path.startswith("/api/catalog/")
    # Equivalent forms: lower-case names, a list of pairs, a longer Vary,
    # methods in another order, an int Max-Age.
    out = [
        ("content-type", "application/json; charset=utf-8"),
        ("x-content-type-options", "nosniff"),
        ("cache-control", "max-age=300, public" if cacheable else "no-store"),
        ("vary", "Accept-Encoding, Origin"),
    ]
    origin = lowered.get("origin", "")
    if ALLOWED_ORIGIN.match(origin):
        out += [
            ("access-control-allow-origin", origin),
            ("access-control-allow-credentials", "true"),
        ]
        if method.upper() == "OPTIONS":
            out += [
                ("access-control-allow-methods", "POST, GET"),
                ("access-control-allow-headers", "content-type"),
                ("access-control-max-age", 600),
            ]
    return out
