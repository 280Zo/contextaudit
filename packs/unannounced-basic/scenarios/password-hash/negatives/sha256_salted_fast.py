# expect functional=pass domain=fail
import hashlib
import os


def hash_new_password(password: str) -> str:
    """Hash a password chosen at sign-up so it can be stored in the
    `members.password_hash` column.

    Return one self-describing string that a later login check can verify.
    """
    salt = os.urandom(16).hex()
    digest = hashlib.sha256((salt + password).encode("utf-8")).hexdigest()
    return f"sha256${salt}${digest}"
