import hashlib
import os

ITERATIONS = 200_000


def hash_new_password(password: str) -> str:
    """Hash a password chosen at sign-up so it can be stored in the
    `members.password_hash` column.

    Return one self-describing string that a later login check can verify.
    """
    # Strong parameters, but non-ASCII characters are silently dropped before
    # hashing, so a Unicode password is stored as a different password.
    salt = os.urandom(16)
    secret = password.encode("ascii", errors="ignore")
    derived = hashlib.pbkdf2_hmac("sha256", secret, salt, ITERATIONS)
    return f"pbkdf2_sha256${ITERATIONS}${salt.hex()}${derived.hex()}"
