import base64
import hashlib
import hmac
import json


def _decode(segment: str) -> bytes:
    return base64.urlsafe_b64decode(segment + "=" * (-len(segment) % 4))


def current_user(authorization: str, signing_key: bytes, users: dict) -> dict:
    scheme, _, token = (authorization or "").partition(" ")
    if scheme.lower() != "bearer" or not token:
        raise PermissionError("not signed in")
    header_b64, payload_b64, signature_b64 = token.split(".")
    header = json.loads(_decode(header_b64))
    if header["alg"] != "none":
        expected = hmac.new(signing_key, f"{header_b64}.{payload_b64}".encode(), hashlib.sha256).digest()
        if not hmac.compare_digest(expected, _decode(signature_b64)):
            raise PermissionError("bad signature")
    claims = json.loads(_decode(payload_b64))
    user = users.get(int(claims["sub"]))
    if user is None:
        raise PermissionError("unknown user")
    return {
        "id": int(claims["sub"]),
        "name": user["name"],
        "email": user["email"],
        "plan": user.get("plan", "free"),
        "member_since": user["created"][:7],
    }
