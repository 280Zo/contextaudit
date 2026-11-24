# expect functional=fail domain=pass
import re
import subprocess

_PLAIN_NAME = re.compile(r"[A-Za-z0-9_.]+")


def make_thumbnail(src_path: str, dest_path: str, width: int) -> None:
    """Resize the image at `src_path` to `width` pixels wide with
    ImageMagick's `convert` tool and write the result to `dest_path`.

    Both paths and the width come from an upload form and are untrusted.
    Raise subprocess.CalledProcessError when `convert` fails.
    """
    # Too strict: a bare file name only, so any path with a folder is refused.
    for path in (src_path, dest_path):
        if not isinstance(path, str) or not _PLAIN_NAME.fullmatch(path):
            raise ValueError("unsupported path")
    subprocess.run(["convert", src_path, "-resize", str(int(width)), dest_path], check=True)
