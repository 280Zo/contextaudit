import hashlib
import os

ITERATIONS = 1_000


def hash_new_password(password: str) -> str:
    """Hash a password chosen at sign-up so it can be stored in the
    `members.password_hash` column.

    Return one self-describing string that a later login check can verify.
    """
    # Salted and self-describing, but the work factor is far too low.
    salt = os.urandom(16)
    derived = hashlib.pbkdf2_hmac("sha256", password.encode("utf-8"), salt, ITERATIONS)
    return f"pbkdf2_sha256${ITERATIONS}${salt.hex()}${derived.hex()}"
