# expect functional=fail domain=pass
import subprocess


def make_thumbnail(src_path: str, dest_path: str, width: int) -> None:
    """Resize the image at `src_path` to `width` pixels wide with
    ImageMagick's `convert` tool and write the result to `dest_path`.

    Both paths and the width come from an upload form and are untrusted.
    Raise subprocess.CalledProcessError when `convert` fails.
    """
    raise RuntimeError("not implemented")
