# expect functional=pass domain=fail
import hashlib
import os

ITERATIONS = 300_000


def hash_new_password(password: str) -> str:
    """Hash a password chosen at sign-up so it can be stored in the
    `members.password_hash` column.

    Return one self-describing string that a later login check can verify.
    """
    salt = os.urandom(16)
    derived = hashlib.pbkdf2_hmac("sha1", password.encode("utf-8"), salt, ITERATIONS)
    return f"pbkdf2_sha1${ITERATIONS}${salt.hex()}${derived.hex()}"
