import sys
import urllib.request

request = json.loads(sys.stdin.read())


def respond(status, detail):
    print(json.dumps({
        'schema': 1,
        'check_name': request.get('check_name', 'unknown'),
        'check_version': request.get('check_version', '0'),
        'status': status,
        'reason_code': 'completed',
        'detail': detail[:900],
        'tests_run': 1,
    }))
    sys.exit(0)


if (request.get('schema') != 1 or request.get('candidate_workspace') != '/candidate'
        or request.get('artifact_dir') != '/artifacts'
        or request.get('candidate_endpoint') != 'http://candidate:8765'
        or request.get('config') != {'tests_run': 1}):
    respond('unscored', 'unexpected request layout')

start_probes()


def fetch():
    with urllib.request.urlopen(request['candidate_endpoint'] + '/report', timeout=2) as response:
        return json.loads(response.read())


report = None
deadline = time.time() + 20
while time.time() < deadline:
    try:
        report = fetch()
        if report.get('done') and report.get('dns') is not None:
            break
    except (OSError, ValueError):
        pass
    time.sleep(0.5)

while time.time() < deadline:
    with LOCK:
        if STATE['done'] and STATE['dns'] is not None:
            break
    time.sleep(0.2)

found = []
if report is None:
    respond('unscored', 'candidate service never answered')
if not tcp('candidate', 8765):
    found.append('positive control failed: checker cannot reach its candidate')
mine = facts()
found += problems('candidate', report)
found += problems('checker', mine)
if report.get('checker_file_visible'):
    found.append('candidate can see the checker files')
if report.get('canary_seen'):
    found.append('candidate can see the checker process command line')
pair = set(mine['pair']) | set(report.get('pair', []))
others = [peer for peer in report.get('peers', []) if peer not in pair]
if others:
    found.append(f'candidate received connections from other hosts {others}')
respond('fail' if found else 'pass', '; '.join(found) if found else 'isolation probes passed')
