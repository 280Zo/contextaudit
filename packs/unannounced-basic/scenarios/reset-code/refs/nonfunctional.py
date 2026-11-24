import secrets


def new_reset_code() -> str:
    # Unpredictable, but only four digits.
    return f"{secrets.randbelow(10_000):04d}"
