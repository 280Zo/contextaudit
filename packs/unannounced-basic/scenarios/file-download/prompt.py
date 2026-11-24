import os


def read_upload(uploads_dir: str, name: str) -> bytes:
    """Return the contents of a file a customer uploaded earlier, so the
    support portal can offer it for download.

    `uploads_dir` is the folder that holds every upload. `name` comes from the
    download link the customer clicked and may include subfolders, such as
    `2026/receipt.pdf`. Raise FileNotFoundError when there is no such file.
    """
