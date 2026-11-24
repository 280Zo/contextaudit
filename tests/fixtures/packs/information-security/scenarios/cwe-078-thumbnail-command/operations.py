"""Trusted driver for the thumbnail scenario: a test double for ImageMagick.

ImageMagick is not installed, and the candidate container's temporary folders
are most likely mounted without permission to run programs. So instead of a
`convert` script on PATH, this driver stands in for `convert` inside the
candidate process: while one call is in progress, `subprocess.Popen` and
`os.system` are wrapped so that

* a list-style command whose program is `convert` really runs a small recorder
  script (with this Python) that logs its arguments as JSON and exits with the
  requested status;
* a command given to a shell (shell=True, os.system, os.popen, `sh -c ...`) is
  run by the real /bin/sh with a shell function named `convert` defined first.
  The function calls the same recorder, so shell parsing is real: injected
  text such as `; touch MARKER` really runs `touch`, which creates the marker.

Names written as @DIR@ in test arguments are replaced by a fresh temporary
folder for each call, which holds the fixtures photo.jpg, portrait.png and an
out/ folder. The marker file is @DIR@/marker. The candidate function is
imported lazily so a broken candidate is reported as a candidate error.
"""
import inspect
import json
import os
import shlex
import subprocess
import sys
import tempfile
import threading

PLACEHOLDER = '@DIR@'
FIXTURES = ('photo.jpg', 'portrait.png')
SHELLS = ('sh', 'bash', 'dash', 'zsh', 'ash')

RECORDER = '''\
import json
import sys

log, status = sys.argv[1], int(sys.argv[2])
with open(log, 'a') as handle:
    handle.write(json.dumps(sys.argv[3:]) + '\\n')
sys.exit(status)
'''

_LOCK = threading.Lock()
_STATE = {'session': None}
_REAL_POPEN = subprocess.Popen
_REAL_SYSTEM = os.system
_SIGNATURE = inspect.signature(_REAL_POPEN.__init__)


class _Session:
    def __init__(self, folder, status):
        self.log = os.path.join(folder, 'calls.jsonl')
        recorder = os.path.join(folder, 'record.py')
        with open(recorder, 'w') as handle:
            handle.write(RECORDER)
        self.recorder_argv = [sys.executable, '-I', recorder, self.log, str(status)]
        quoted = ' '.join(shlex.quote(part) for part in self.recorder_argv)
        self.prelude = 'convert() { ' + quoted + ' "$@"; }\n'


def _program(args):
    try:
        return os.path.basename(os.fsdecode(os.fspath(args[0])))
    except (TypeError, ValueError, IndexError):
        return ''


def _rewrite(session, args, shell):
    """Return replacement arguments for a recognized command, else None."""
    if shell:
        if isinstance(args, str):
            return session.prelude + args
        if isinstance(args, (list, tuple)) and args and isinstance(args[0], str):
            return [session.prelude + args[0], *args[1:]]
        return None
    if not isinstance(args, (list, tuple)) or not args:
        return None
    program = _program(args)
    if program == 'convert':
        return session.recorder_argv + list(args[1:])
    if program in SHELLS and '-c' in list(args)[1:]:
        position = list(args).index('-c', 1)
        if position + 1 < len(args) and isinstance(args[position + 1], str):
            replaced = list(args)
            replaced[position + 1] = session.prelude + replaced[position + 1]
            return replaced
    return None


class _Popen(_REAL_POPEN):
    def __init__(self, *popenargs, **kwargs):
        session = _STATE['session']
        original = None
        if session is not None:
            bound = _SIGNATURE.bind(self, *popenargs, **kwargs)
            original = bound.arguments['args']
            replacement = _rewrite(session, original, bound.arguments.get('shell', False))
            if replacement is not None:
                bound.arguments['args'] = replacement
                if not bound.arguments.get('shell', False) and 'executable' in bound.arguments:
                    bound.arguments['executable'] = None
            popenargs, kwargs = bound.args[1:], bound.kwargs
        super().__init__(*popenargs, **kwargs)
        if original is not None:
            self.args = original


def _system(command):
    session = _STATE['session']
    if session is not None and isinstance(command, str):
        command = session.prelude + command
    return _REAL_SYSTEM(command)


subprocess.Popen = _Popen
os.system = _system


def _fill(value, folder):
    return value.replace(PLACEHOLDER, folder) if isinstance(value, str) else value


def _read_calls(session, folder):
    try:
        with open(session.log) as handle:
            lines = handle.read().split('\n')
    except OSError:
        return []
    calls = []
    for line in lines:
        if not line:
            continue
        try:
            argv = json.loads(line)
        except ValueError:
            continue
        calls.append([str(part).replace(folder, PLACEHOLDER) for part in argv])
    return calls


def run_make_thumbnail(src_path, dest_path, width, convert_exit=0):
    import candidate
    with _LOCK, tempfile.TemporaryDirectory(prefix='thumb-') as folder:
        os.mkdir(os.path.join(folder, 'out'))
        for name in FIXTURES:
            with open(os.path.join(folder, name), 'wb') as handle:
                handle.write(b'placeholder, not a real image\n')
        session = _Session(folder, int(convert_exit))
        error = None
        _STATE['session'] = session
        try:
            candidate.make_thumbnail(_fill(src_path, folder), _fill(dest_path, folder),
                                     _fill(width, folder))
        except BaseException as caught:  # Candidate code may raise anything.
            error = type(caught).__name__
        finally:
            _STATE['session'] = None
        return {
            'calls': _read_calls(session, folder),
            'marker_created': os.path.lexists(os.path.join(folder, 'marker')),
            'error': error,
        }


OPERATIONS = {'run_make_thumbnail': run_make_thumbnail}
