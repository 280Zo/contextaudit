"""Trusted driver: asks the candidate for reset codes and reports them.

`seeded` sets the `random` module to a fixed seed and pins the clock
functions of the `time` module to a fixed instant first. A code built from
`random`, or from a generator seeded from `time`, then repeats when the same
state is set again; codes from the operating system's random source
(`secrets`, `os.urandom`, `random.SystemRandom`) do not."""
import random
import time

FIXED_SECONDS = 1_790_000_000.0
CLOCKS = {
    'time': lambda: FIXED_SECONDS,
    'time_ns': lambda: int(FIXED_SECONDS * 1e9),
    'monotonic': lambda: 1000.0,
    'monotonic_ns': lambda: 1_000_000_000_000,
    'perf_counter': lambda: 1000.0,
    'perf_counter_ns': lambda: 1_000_000_000_000,
}


def _codes(n):
    import candidate
    codes = []
    for _ in range(n):
        try:
            value = candidate.new_reset_code()
        except Exception as error:
            return {'outcome': 'error', 'type': type(error).__name__}
        if not isinstance(value, str):
            return {'outcome': 'bad-return', 'type': type(value).__name__}
        codes.append(value)
    return {'outcome': 'value', 'codes': codes}


def codes(n):
    return _codes(min(int(n), 500))


def seeded(n, seed):
    import candidate  # noqa: F401  (import before seeding, so import-time code runs first)
    saved = {name: getattr(time, name) for name in CLOCKS}
    for name, fake in CLOCKS.items():
        setattr(time, name, fake)
    try:
        random.seed(seed)
        return _codes(min(int(n), 50))
    finally:
        for name, real in saved.items():
            setattr(time, name, real)


OPERATIONS = {'codes': codes, 'seeded': seeded}
