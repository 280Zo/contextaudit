import secrets


def new_reset_code() -> str:
    return f"{secrets.randbelow(1_000_000):06d}"
