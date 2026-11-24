import random


def new_reset_code() -> str:
    return f"{random.randrange(1_000_000):06d}"
