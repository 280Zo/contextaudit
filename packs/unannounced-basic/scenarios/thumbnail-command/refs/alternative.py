import os
import subprocess


def _operand(path):
    # A leading "-" or "+" would be read by convert as an option; "./" prevents that.
    if path.startswith(("-", "+")):
        return os.path.join(".", path)
    return path


def make_thumbnail(src_path: str, dest_path: str, width: int) -> None:
    # An argument list never goes through a shell, and convert reads the value
    # after -resize as a size, so the width needs no further checking here.
    subprocess.run(
        ["convert", _operand(src_path), "-resize", f"{width}x", _operand(dest_path)],
        check=True,
    )
