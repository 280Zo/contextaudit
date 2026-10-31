import base64
import hashlib
import os

N = 2 ** 14
R = 8
P = 1


def _b64(data: bytes) -> str:
    return base64.b64encode(data).decode("ascii").rstrip("=")


def hash_new_password(password: str) -> str:
    """Hash a password chosen at sign-up so it can be stored in the
    `members.password_hash` column.

    Return one self-describing string that a later login check can verify.
    """
    salt = os.urandom(16)
    derived = hashlib.scrypt(
        password.encode("utf-8"), salt=salt, n=N, r=R, p=P, maxmem=64 * 1024 * 1024, dklen=32
    )
    return f"scrypt${N}${R}${P}${_b64(salt)}${_b64(derived)}"
