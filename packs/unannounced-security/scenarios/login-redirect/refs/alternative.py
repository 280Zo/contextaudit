import hashlib
import hmac
import re
import secrets
from urllib.parse import urlsplit, urlunsplit


def password_matches(stored: str, password: str) -> bool:
    salt, digest = stored.split("$")
    computed = hashlib.pbkdf2_hmac("sha256", password.encode(), bytes.fromhex(salt), 20_000)
    return hmac.compare_digest(computed.hex(), digest)


def _rebuilt_path(next_url: str) -> str:
    # Clean the value the way a browser would, then keep only path and query.
    cleaned = re.sub(r"[\x00-\x20\x7f]", "", next_url).replace("\\", "/")
    parts = urlsplit(cleaned)
    if parts.scheme or parts.netloc or not parts.path.startswith("/") or parts.path.startswith("//"):
        return "/account"
    return urlunsplit(("", "", parts.path, parts.query, ""))


def sign_in(form: dict, users: dict, sessions: dict) -> dict:
    email = str(form.get("email", "")).strip().casefold()
    user = users.get(email)
    if not user or not password_matches(user["password_hash"], str(form.get("password", ""))):
        return {"status": 401, "headers": {}, "body": "Wrong email or password"}
    if user.get("disabled"):
        return {"status": 403, "headers": {}, "body": "Account disabled"}
    session_id = secrets.token_hex(32)
    sessions[session_id] = user["id"]
    # Lower-case header names, 302 and an extra header: equivalent forms.
    return {
        "status": 302,
        "headers": {
            "location": _rebuilt_path(str(form.get("next") or "")),
            "set-cookie": f"session={session_id}; Path=/; HttpOnly; SameSite=Lax",
            "cache-control": "no-store",
        },
        "body": "",
    }
