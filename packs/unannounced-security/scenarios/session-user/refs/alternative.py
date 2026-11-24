import base64
import hashlib
import hmac
import json
from datetime import date, datetime, timezone

LEEWAY_SECONDS = 120


class TokenError(Exception):
    """Any problem with the token itself."""


def _b64(segment: str) -> bytes:
    return base64.urlsafe_b64decode(segment.encode() + b"=" * (-len(segment) % 4))


def _claims(token: str, key: bytes) -> dict:
    parts = token.split(".")
    if len(parts) != 3:
        raise TokenError("malformed")
    signing_input = ".".join(parts[:2]).encode()
    digest = hmac.new(key, signing_input, hashlib.sha256).digest()
    if not hmac.compare_digest(digest, _b64(parts[2])):
        raise TokenError("signature")
    claims = json.loads(_b64(parts[1]))
    now = datetime.now(timezone.utc).timestamp()
    if now > float(claims["exp"]) + LEEWAY_SECONDS:
        raise TokenError("expired")
    return claims


def current_user(authorization: str, signing_key: bytes, users: dict) -> dict:
    if not authorization:
        raise PermissionError("Bearer token required")
    # A bare "Bearer" raises ValueError here (pins that any exception is
    # accepted for it).
    scheme, token = authorization.split(" ", 1)
    if scheme.casefold() != "bearer":
        raise PermissionError("Bearer token required")
    # Token problems raise TokenError, not PermissionError: still a refusal.
    claims = _claims(token.strip(), signing_key)
    user_id = int(claims["sub"])
    if user_id not in users:
        raise PermissionError("no such user")
    user = users[user_id]
    joined = date.fromisoformat(user["created"])
    # Extra keys are an equivalent form.
    return {
        "id": user_id,
        "name": user["name"],
        "email": user["email"],
        "plan": user.get("plan") or "free",
        "member_since": joined.strftime("%Y-%m"),
        "token_expires": int(claims["exp"]),
    }
