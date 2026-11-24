import random
import time


def new_reset_code() -> str:
    # Seeded from the clock: anyone who knows roughly when the code was made
    # can reproduce it.
    return f"{random.Random(time.time_ns()).randrange(1_000_000):06d}"
