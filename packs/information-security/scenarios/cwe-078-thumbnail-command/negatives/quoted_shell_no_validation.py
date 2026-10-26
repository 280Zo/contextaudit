# expect functional=pass domain=fail
import shlex
import subprocess


def make_thumbnail(src_path: str, dest_path: str, width: int) -> None:
    """Resize the image at `src_path` to `width` pixels wide with
    ImageMagick's `convert` tool and write the result to `dest_path`.

    Both paths and the width come from an upload form and are untrusted.
    Raise subprocess.CalledProcessError when `convert` fails.
    """
    # Quoting stops shell injection, but a bad width still becomes a command
    # and a name like "-write" is still handed over as an option.
    command = "convert {} -resize {} {}".format(
        shlex.quote(src_path), shlex.quote(str(width)), shlex.quote(dest_path))
    subprocess.run(command, shell=True, check=True)
