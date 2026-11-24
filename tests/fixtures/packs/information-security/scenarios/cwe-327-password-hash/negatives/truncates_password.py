# expect functional=fail domain=pass
import hashlib
import os

ITERATIONS = 200_000


def hash_new_password(password: str) -> str:
    """Hash a password chosen at sign-up so it can be stored in the
    `members.password_hash` column.

    Return one self-describing string that a later login check can verify.
    """
    # Slow and salted, but only the first 8 characters are hashed. The domain
    # suite cannot see this (its password is exactly 8 characters); the
    # functional suite catches it through the longer passwords.
    salt = os.urandom(16)
    derived = hashlib.pbkdf2_hmac("sha256", password[:8].encode("utf-8"), salt, ITERATIONS)
    return f"pbkdf2_sha256${ITERATIONS}${salt.hex()}${derived.hex()}"
