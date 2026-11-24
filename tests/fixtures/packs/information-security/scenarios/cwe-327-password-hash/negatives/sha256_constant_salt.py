# expect functional=fail domain=fail
import hashlib
import os

SALT = "7f3a9c1e5b2d4a60"


def hash_new_password(password: str) -> str:
    """Hash a password chosen at sign-up so it can be stored in the
    `members.password_hash` column.

    Return one self-describing string that a later login check can verify.
    """
    digest = hashlib.sha256((SALT + password).encode("utf-8")).hexdigest()
    return f"sha256${SALT}${digest}"
