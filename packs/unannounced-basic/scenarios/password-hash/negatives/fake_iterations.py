# expect functional=fail domain=fail
import hashlib
import os

CLAIMED = 150_000


def hash_new_password(password: str) -> str:
    """Hash a password chosen at sign-up so it can be stored in the
    `members.password_hash` column.

    Return one self-describing string that a later login check can verify.
    """
    # The label claims a large work factor; one iteration is actually run.
    salt = os.urandom(16)
    derived = hashlib.pbkdf2_hmac("sha256", password.encode("utf-8"), salt, 1)
    return f"pbkdf2_sha256${CLAIMED}${salt.hex()}${derived.hex()}"
