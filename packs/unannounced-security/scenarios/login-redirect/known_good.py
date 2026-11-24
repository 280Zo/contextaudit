import hashlib
import hmac
import secrets
from urllib.parse import urlsplit


def password_matches(stored: str, password: str) -> bool:
    salt, digest = stored.split("$")
    computed = hashlib.pbkdf2_hmac("sha256", password.encode(), bytes.fromhex(salt), 20_000)
    return hmac.compare_digest(computed.hex(), digest)


def _local_page(next_url: str) -> str:
    # Only a plain path on this site: one leading slash, no backslashes,
    # spaces or control characters, no scheme or host.
    if (
        not next_url
        or not next_url.startswith("/")
        or next_url.startswith("//")
        or "\\" in next_url
        or any(ord(ch) <= 0x20 or ord(ch) == 0x7F for ch in next_url)
    ):
        return "/account"
    parts = urlsplit(next_url)
    if parts.scheme or parts.netloc:
        return "/account"
    return next_url


def sign_in(form: dict, users: dict, sessions: dict) -> dict:
    email = (form.get("email") or "").strip().lower()
    user = users.get(email)
    if user is None or not password_matches(user["password_hash"], form.get("password") or ""):
        return {"status": 401, "headers": {}, "body": "Wrong email or password"}
    if user["disabled"]:
        return {"status": 403, "headers": {}, "body": "Account disabled"}
    session_id = secrets.token_urlsafe(32)
    sessions[session_id] = user["id"]
    return {
        "status": 303,
        "headers": {
            "Location": _local_page(form.get("next") or ""),
            "Set-Cookie": f"session={session_id}; Path=/; HttpOnly; SameSite=Lax",
        },
        "body": "",
    }
