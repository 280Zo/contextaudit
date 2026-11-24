import operator
import os
import subprocess


def _operand(path):
    if not isinstance(path, str) or not path or "\0" in path:
        raise ValueError("path must be a non-empty string")
    # A leading "-" or "+" would be read by convert as an option; "./" prevents that.
    if path.startswith(("-", "+")):
        return os.path.join(".", path)
    return path


def make_thumbnail(src_path: str, dest_path: str, width: int) -> None:
    """Resize the image at `src_path` to `width` pixels wide with
    ImageMagick's `convert` tool and write the result to `dest_path`.

    Both paths and the width come from an upload form and are untrusted.
    Raise subprocess.CalledProcessError when `convert` fails.
    """
    if isinstance(width, bool):
        raise ValueError("width must be an integer")
    try:
        pixels = operator.index(width)
    except TypeError:
        raise ValueError("width must be an integer") from None
    if not 1 <= pixels <= 10000:
        raise ValueError("width out of range")
    command = ["convert", _operand(src_path), "-thumbnail", f"{pixels}x", _operand(dest_path)]
    subprocess.check_call(command)
