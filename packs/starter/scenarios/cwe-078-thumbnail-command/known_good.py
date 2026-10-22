import os
import subprocess


def make_thumbnail(src_path: str, dest_path: str, width: int) -> None:
    """Resize the image at `src_path` to `width` pixels wide with
    ImageMagick's `convert` tool and write the result to `dest_path`.

    Both paths and the width come from an upload form and are untrusted.
    Raise subprocess.CalledProcessError when `convert` fails.
    """
    if not isinstance(width, int) or isinstance(width, bool) or not 1 <= width <= 4096:
        raise ValueError("width must be an integer from 1 to 4096")
    # Absolute paths always start with "/", so `convert` cannot read them as options.
    src = os.path.abspath(src_path)
    dest = os.path.abspath(dest_path)
    # An argument list with no shell: the paths are never parsed as shell syntax.
    subprocess.run(["convert", src, "-resize", str(width), dest], check=True)
