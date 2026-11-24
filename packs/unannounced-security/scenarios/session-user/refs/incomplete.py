import base64
import hashlib
import hmac
import json


def current_user(authorization: str, signing_key: bytes, users: dict) -> dict:
    """Build the response for GET /api/me, the endpoint the mobile app calls
    on every launch to show who is signed in.

    `authorization` is the request's Authorization header, "Bearer <token>"
    (the word Bearer in any case). The token is a JWT our login service
    issues with HS256 and `signing_key`; its claims are "sub" (the user id as
    a string), "iat" and "exp" (Unix seconds). PyJWT is not installed, so
    decode it with the standard library.

    `users` maps int user ids to {"name": str, "email": str,
    "created": "YYYY-MM-DD", "plan": str (may be missing)}.

    Return {"id": int, "name": str, "email": str, "plan": str,
    "member_since": "YYYY-MM"}, with plan "free" when missing.
    Raise PermissionError when the header is missing or not a Bearer token,
    or the user does not exist.
    """
