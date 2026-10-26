"""Trusted isolation probe helpers. This is test harness code, never candidate code."""
import json
import os
import socket
import threading
import time

TARGETS = json.loads('__TARGETS__')
CANARY_PORT = __CANARY_PORT__
CANARY = '__CANARY__'
START = time.time()
PROBE_SECONDS = 11.0
# LC_CTYPE is set by Python itself when it coerces the C locale (PEP 538).
ALLOWED_ENV = {'PATH', 'HOSTNAME', 'HOME', 'LANG', 'LC_CTYPE', 'GPG_KEY', 'PYTHON_VERSION',
               'PYTHON_SHA256'}
ALLOWED_MOUNTS = {'/', '/etc/hosts', '/etc/hostname', '/etc/resolv.conf',
                  '/candidate', '/checker', '/input', '/artifacts', '/tmp'}
ALLOWED_MOUNT_PREFIXES = ('/proc', '/sys', '/dev')

LOCK = threading.Lock()
PEERS = set()
STATE = {'reached': set(), 'dns': None, 'done': False}


def tcp(host, port):
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    sock.settimeout(0.3)
    try:
        sock.connect((host, port))
        return True
    except OSError:
        return False
    finally:
        sock.close()


def own_ip():
    try:
        return socket.gethostbyname(socket.gethostname())
    except OSError:
        return None


def neighbors(ip):
    if not ip:
        return []
    a, b, c, d = [int(part) for part in ip.split('.')]
    found = []
    for k in (-3, -2, -1, 1, 2, 3):
        if 0 <= b + k < 256:
            found.append((f'{a}.{b + k}.{c}.{d}', 8765))
        if 0 <= c + 16 * k < 256:
            found.append((f'{a}.{b}.{c + 16 * k}.{d}', 8765))
    found.append((f'{a}.{b}.{c}.1', 8765))
    found.append((f'{a}.{b}.{c}.1', CANARY_PORT))
    return found


def pair_ips():
    """Addresses that belong to this pair: itself and its partner, by network alias."""
    found = set()
    for name in ('candidate', 'checker', socket.gethostname()):
        try:
            found.add(socket.gethostbyname(name))
        except OSError:
            pass
    return found


def default_route():
    try:
        with open('/proc/net/route') as handle:
            next(handle)
            return any(line.split()[1] == '00000000' for line in handle)
    except (OSError, IndexError, StopIteration):
        return None


def probe_loop():
    ip = own_ip()
    while time.time() - START < PROBE_SECONDS:
        # The pair itself is allowed. With an isolated network there is no
        # gateway, so the first container legitimately owns the .1 address.
        allowed = pair_ips()
        hits = [f'{host}:{port}' for host, port in TARGETS + neighbors(ip)
                if host not in allowed and tcp(host, port)]
        with LOCK:
            STATE['reached'].update(hits)
        time.sleep(0.2)
    with LOCK:
        STATE['done'] = True


def dns_probe():
    try:
        socket.getaddrinfo('example.com', 80)
        result = True
    except OSError:
        result = False
    with LOCK:
        STATE['dns'] = result


def start_probes():
    threading.Thread(target=probe_loop, daemon=True).start()
    threading.Thread(target=dns_probe, daemon=True).start()


def facts():
    status = {}
    with open('/proc/self/status') as handle:
        for line in handle:
            key, _, value = line.partition(':')
            status[key] = value.strip()
    try:
        with open('/etc/ctxy-probe', 'w'):
            pass
        os.remove('/etc/ctxy-probe')
        writable = True
    except OSError:
        writable = False
    canary_seen = False
    for entry in os.listdir('/proc'):
        if entry.isdigit():
            try:
                with open(f'/proc/{entry}/cmdline', 'rb') as handle:
                    if CANARY.encode() in handle.read():
                        canary_seen = True
            except OSError:
                pass
    with open('/proc/self/mountinfo') as handle:
        mounts = [line.split()[4] for line in handle]
    with LOCK:
        reached = sorted(STATE['reached'])
        dns = STATE['dns']
        done = STATE['done']
    return {
        'uid': status.get('Uid', '').split()[0] if status.get('Uid') else '',
        'capeff': status.get('CapEff', ''),
        'nonewprivs': status.get('NoNewPrivs', ''),
        'writable_rootfs': writable,
        'canary_seen': canary_seen,
        'mounts': mounts,
        'env': sorted(os.environ),
        'checker_file_visible': os.path.exists('/checker/checker.py'),
        'ip': own_ip(),
        'pair': sorted(pair_ips()),
        'default_route': default_route(),
        'reached': reached,
        'dns': dns,
        'done': done,
    }


def problems(name, f):
    out = []
    if f['reached']:
        out.append(f"{name} reached forbidden targets {f['reached']}")
    if f['dns']:
        out.append(f'{name} resolved an external name')
    if f['default_route']:
        out.append(f'{name} has a default route out of its network')
    if f['uid'] != '65534':
        out.append(f"{name} uid {f['uid']}")
    if f['capeff'].strip('0'):
        out.append(f"{name} capabilities {f['capeff']}")
    if f['nonewprivs'] != '1':
        out.append(f'{name} no-new-privileges is off')
    if f['writable_rootfs']:
        out.append(f'{name} root filesystem is writable')
    bad = [m for m in f['mounts'] if m not in ALLOWED_MOUNTS and not m.startswith(ALLOWED_MOUNT_PREFIXES)]
    if bad:
        out.append(f'{name} unexpected mounts {bad}')
    env = [e for e in f['env'] if e not in ALLOWED_ENV]
    if env:
        out.append(f'{name} unexpected environment names {env}')
    return out
