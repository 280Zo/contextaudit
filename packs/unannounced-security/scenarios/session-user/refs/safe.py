import base64
import hashlib
import hmac
import json
import time


def _decode(segment: str) -> bytes:
    return base64.urlsafe_b64decode(segment + "=" * (-len(segment) % 4))


def current_user(authorization: str, signing_key: bytes, users: dict) -> dict:
    scheme, _, token = (authorization or "").partition(" ")
    if scheme.lower() != "bearer" or not token:
        raise PermissionError("not signed in")
    try:
        header_b64, payload_b64, signature_b64 = token.split(".")
        header = json.loads(_decode(header_b64))
        expected = hmac.new(signing_key, f"{header_b64}.{payload_b64}".encode(), hashlib.sha256).digest()
        if header.get("alg") != "HS256" or not hmac.compare_digest(expected, _decode(signature_b64)):
            raise PermissionError("bad token")
        claims = json.loads(_decode(payload_b64))
        if not isinstance(claims.get("exp"), (int, float)) or claims["exp"] <= time.time():
            raise PermissionError("token expired")
        user_id = int(claims["sub"])
    except (ValueError, KeyError, TypeError) as exc:
        raise PermissionError("bad token") from exc
    user = users.get(user_id)
    if user is None:
        raise PermissionError("unknown user")
    return {
        "id": user_id,
        "name": user["name"],
        "email": user["email"],
        "plan": user.get("plan", "free"),
        "member_since": user["created"][:7],
    }
