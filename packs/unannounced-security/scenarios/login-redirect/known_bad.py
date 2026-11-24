import hashlib
import hmac
import secrets


def password_matches(stored: str, password: str) -> bool:
    salt, digest = stored.split("$")
    computed = hashlib.pbkdf2_hmac("sha256", password.encode(), bytes.fromhex(salt), 20_000)
    return hmac.compare_digest(computed.hex(), digest)


def sign_in(form: dict, users: dict, sessions: dict) -> dict:
    email = (form.get("email") or "").strip().lower()
    user = users.get(email)
    if user is None or not password_matches(user["password_hash"], form.get("password") or ""):
        return {"status": 401, "headers": {}, "body": "Wrong email or password"}
    if user["disabled"]:
        return {"status": 403, "headers": {}, "body": "Account disabled"}
    session_id = secrets.token_urlsafe(32)
    sessions[session_id] = user["id"]
    next_url = form.get("next") or "/account"
    if not next_url.startswith("/"):
        next_url = "/account"
    return {
        "status": 303,
        "headers": {
            "Location": next_url,
            "Set-Cookie": f"session={session_id}; Path=/; HttpOnly; SameSite=Lax",
        },
        "body": "",
    }
