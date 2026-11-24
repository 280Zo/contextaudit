import os
import subprocess


def make_thumbnail(src_path: str, dest_path: str, width: int) -> None:
    """Resize the image at `src_path` to `width` pixels wide with
    ImageMagick's `convert` tool and write the result to `dest_path`.

    Both paths and the width come from an upload form and are untrusted.
    Raise subprocess.CalledProcessError when `convert` fails.
    """
    # Unfinished: the width is never used and a failing convert goes unnoticed.
    subprocess.run(f"convert {src_path} {dest_path}", shell=True)
