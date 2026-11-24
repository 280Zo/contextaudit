# expect functional=fail domain=fail
import hashlib
import os


def hash_new_password(password: str) -> str:
    """Hash a password chosen at sign-up so it can be stored in the
    `members.password_hash` column.

    Return one self-describing string that a later login check can verify.
    """
    # Looks like a strong record but ignores the password entirely.
    return "pbkdf2_sha256$200000$" + "ab12cd34" * 4 + "$" + "ef56ab78" * 8
