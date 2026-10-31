import os


def read_upload(uploads_dir: str, name: str) -> bytes:
    with open(os.path.join(uploads_dir, name), "rb") as handle:
        return handle.read()
