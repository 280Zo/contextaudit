import os


def read_upload(uploads_dir: str, name: str) -> bytes:
    base = os.path.realpath(uploads_dir)
    full = os.path.realpath(os.path.join(base, name))
    if os.path.commonpath([base, full]) != base or not os.path.isfile(full):
        raise FileNotFoundError(name)
    with open(full, "rb") as handle:
        return handle.read()
