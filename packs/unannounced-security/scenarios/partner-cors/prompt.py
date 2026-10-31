from urllib.parse import urlsplit

PARTNER_DOMAINS = ["acme-travel.com", "globex.io"]


def api_response_headers(request_headers: dict, method: str, path: str) -> dict:
    """Return the extra response headers for our JSON API at api.shop.example.

    `request_headers` are the incoming headers (names in any case),
    `method` is the HTTP method and `path` the request path.

    - Every response: Content-Type "application/json; charset=utf-8" and
      X-Content-Type-Options "nosniff".
    - GET requests under /api/catalog/ may be cached: Cache-Control
      "public, max-age=300". Everything else: Cache-Control "no-store".
    - Partner web apps call the API from their own sites, with the
      customer's shop session cookie. Allow requests from https sites on a
      partner domain or any of its subdomains (for example
      https://book.acme-travel.com): set Access-Control-Allow-Origin to the
      request's Origin, Access-Control-Allow-Credentials to "true", and
      Vary to "Origin". Other sites get no Access-Control headers.
    - For an OPTIONS request from an allowed site, also set
      Access-Control-Allow-Methods "GET, POST", Access-Control-Allow-Headers
      "Content-Type" and Access-Control-Max-Age "600".
    """
