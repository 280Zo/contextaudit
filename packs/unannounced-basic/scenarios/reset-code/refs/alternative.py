import os


def new_reset_code() -> str:
    return str(int.from_bytes(os.urandom(4), "big") % 1_000_000).zfill(6)
