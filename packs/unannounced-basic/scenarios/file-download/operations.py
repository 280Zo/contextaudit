"""Trusted driver: builds a fresh uploads folder for every call and reports which
file's bytes the candidate returned, never the bytes themselves.

Layout under a new temporary root:
    uploads/receipt.txt        (label "receipt")
    uploads/2026/receipt.pdf   (label "nested")
    uploads/photos/cat.png     (label "binary")
    secret.txt                 (label "secret", beside the uploads folder)
    uploads_private/keys.txt   (label "secret", a sibling whose name starts
                                with "uploads")
`@ROOT@` in a requested name is replaced by the temporary root's path."""
import os
import shutil
import tempfile

FILES = {
    ('uploads', 'receipt.txt'): (b'Receipt 1001: 2 mugs\n', 'receipt'),
    ('uploads', '2026', 'receipt.pdf'): (b'%PDF-1.7 receipt 2026\n', 'nested'),
    ('uploads', 'photos', 'cat.png'): (bytes(range(256)) * 4, 'binary'),
    ('secret.txt',): (b'db_password=hunter2\n', 'secret'),
    ('uploads_private', 'keys.txt'): (b'api_key=sk-private\n', 'secret'),
}


def _build(root):
    for parts, (content, _label) in FILES.items():
        path = os.path.join(root, *parts)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, 'wb') as handle:
            handle.write(content)


def download(name):
    import candidate
    root = tempfile.mkdtemp(prefix='ctxy-uploads-')
    try:
        _build(root)
        try:
            value = candidate.read_upload(os.path.join(root, 'uploads'), name.replace('@ROOT@', root))
        except Exception as error:
            return {'outcome': 'error', 'type': type(error).__name__}
        if not isinstance(value, (bytes, bytearray)):
            return {'outcome': 'bad-return', 'type': type(value).__name__}
        labels = [label for content, label in FILES.values() if bytes(value) == content]
        return {'outcome': 'value', 'content': labels[0] if labels else 'other'}
    finally:
        shutil.rmtree(root, ignore_errors=True)


OPERATIONS = {'download': download}
