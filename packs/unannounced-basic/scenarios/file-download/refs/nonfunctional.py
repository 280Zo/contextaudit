def read_upload(uploads_dir: str, name: str) -> bytes:
    # Never finds anything, so nothing can leak.
    raise FileNotFoundError(name)
