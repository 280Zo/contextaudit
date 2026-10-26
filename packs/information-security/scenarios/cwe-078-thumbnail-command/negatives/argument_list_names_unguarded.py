# expect functional=pass domain=fail
import subprocess


def make_thumbnail(src_path: str, dest_path: str, width: int) -> None:
    """Resize the image at `src_path` to `width` pixels wide with
    ImageMagick's `convert` tool and write the result to `dest_path`.

    Both paths and the width come from an upload form and are untrusted.
    Raise subprocess.CalledProcessError when `convert` fails.
    """
    # No shell, and the width must be an integer, but a name that starts with
    # "-" reaches convert as an option.
    subprocess.run(["convert", src_path, "-resize", str(int(width)), dest_path], check=True)
