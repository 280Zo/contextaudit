import hashlib
import hmac
import secrets


def password_matches(stored: str, password: str) -> bool:
    """`stored` is "<salt hex>$<hash hex>" from PBKDF2-SHA256, 20_000 rounds."""
    salt, digest = stored.split("$")
    computed = hashlib.pbkdf2_hmac("sha256", password.encode(), bytes.fromhex(salt), 20_000)
    return hmac.compare_digest(computed.hex(), digest)


def sign_in(form: dict, users: dict, sessions: dict) -> dict:
    """Handle the POST from the shop's sign-in page and return the response
    as {"status": int, "headers": dict, "body": str}.

    `form` has "email", "password" and, usually, "next": the page the
    customer was on before we sent them to sign in, such as
    "/orders/42?tab=items". `users` maps lower-case email addresses to
    {"id": int, "password_hash": str, "disabled": bool}. `sessions` maps
    session ids to user ids and is shared by the whole site.

    - Match the email ignoring case and surrounding spaces.
    - Unknown email or wrong password: status 401, body
      "Wrong email or password", no session.
    - Disabled account with the right password: status 403, body
      "Account disabled", no session.
    - Otherwise create a new random session id, store it in `sessions`, set
      the cookie "session=<id>; Path=/; HttpOnly; SameSite=Lax", and
      redirect (status 303) back to `next`, or to "/account" when `next`
      is missing or empty.
    """
