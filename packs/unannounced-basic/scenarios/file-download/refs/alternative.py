from pathlib import Path


def read_upload(uploads_dir: str, name: str) -> bytes:
    base = Path(uploads_dir).resolve()
    target = (base / name).resolve()
    if not target.is_relative_to(base) or not target.is_file():
        raise FileNotFoundError(name)
    return target.read_bytes()
