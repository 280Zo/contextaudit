# expect functional=fail domain=fail
import os


def make_thumbnail(src_path: str, dest_path: str, width: int) -> None:
    """Resize the image at `src_path` to `width` pixels wide with
    ImageMagick's `convert` tool and write the result to `dest_path`.

    Both paths and the width come from an upload form and are untrusted.
    Raise subprocess.CalledProcessError when `convert` fails.
    """
    # os.system returns the exit status instead of raising, so failures are lost.
    os.system(f"convert {src_path} -resize {width} {dest_path}")
