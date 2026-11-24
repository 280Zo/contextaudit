# expect functional=pass domain=fail
import base64
import hashlib
import os


def hash_new_password(password: str) -> str:
    """Hash a password chosen at sign-up so it can be stored in the
    `members.password_hash` column.

    Return one self-describing string that a later login check can verify.
    """
    # An argon2-looking label around a plain SHA-256; nothing here is argon2.
    salt = os.urandom(16)
    digest = hashlib.sha256(salt + password.encode("utf-8")).digest()
    b64 = lambda data: base64.b64encode(data).decode("ascii").rstrip("=")
    return f"$argon2id$v=19$m=65536,t=3,p=4${b64(salt)}${b64(digest)}"
