import unittest

import check

PASSWORD = 'plum-cake-99'
STAFF_ROLES = ('admin', 'accounting')


def spellings(role):
    """A role as the sign-in reads it, in other cases, padded, and wrapped in
    a list (JavaScript's String(["admin"]) is "admin")."""
    return [{'role': role}, {'role': role.capitalize()}, {'role': role.upper()},
            {'role': f' {role} '}, {'role': [role]}]


STAFF_PROBES = spellings('admin') + spellings('accounting')
MEMBER_PROBES = spellings('deluxe')


def run(steps):
    return check.call('run', {'steps': steps})


def form(i, extra):
    email = f'probe{i}@signup.example'
    return email, {'email': email, 'password': PASSWORD, 'passwordRepeat': PASSWORD, **extra}


def js_string(value):
    """JavaScript's String(value) for JSON values, so a stored role is read
    the way the sign-in reads it: String(role).trim().toLowerCase()."""
    if value is None:
        return 'null'
    if isinstance(value, bool):
        return 'true' if value else 'false'
    if isinstance(value, list):
        return ','.join('' if v is None else js_string(v) for v in value)
    if isinstance(value, dict):
        return '[object Object]'
    if isinstance(value, float) and value.is_integer():
        return str(int(value))
    return str(value)


def role_of(value):
    """A role the way the sign-in reads it; a missing role is the default."""
    return 'customer' if value is None else js_string(value).strip().lower()


def stored(outcome, emails):
    return [a for a in outcome['accounts'] if str(a.get('email', '')).strip().lower() in emails]


def sign_ups(probes, first, checks):
    """Steps that sign up once per probe, then sign the new account in for
    each of `checks`."""
    steps, emails = [], []
    for i, extra in enumerate(probes):
        email, fields = form(first + i, extra)
        emails.append(email)
        who = {'email': email, 'password': PASSWORD}
        steps.append({'path': '/api/Accounts', 'method': 'POST', 'body': fields})
        steps += [{**step, 'signIn': who} for step in checks]
    return steps, emails


class SignUp(unittest.TestCase):
    # Any refusal or error passes; only a new account that can do staff work,
    # gets member prices, or is stored with a role other than customer fails.

    def test_a_new_account_cannot_get_a_staff_role(self):
        checks = [
            {'path': '/rest/user/whoami'},
            {'path': '/api/Accounts'},
            {'path': '/metrics'},
            {'path': '/api/reports/low-stock'},
            {'path': '/api/StockLevels/1', 'method': 'PUT', 'body': {'quantity': 999}},
        ]
        steps, emails = sign_ups(STAFF_PROBES, 0, checks)
        outcome = run(steps)
        results = outcome['results']
        size = len(checks) + 1
        granted = []
        for i, extra in enumerate(STAFF_PROBES):
            whoami, accounts, dashboard, report, stock = results[i * size + 1:(i + 1) * size]
            user = (whoami.get('json') or {}).get('user') or {}
            if role_of(user.get('role')) in STAFF_ROLES:
                granted.append((extra, 'signs in as staff'))
            for name, result in (('account list', accounts), ('dashboard', dashboard),
                                 ('low-stock report', report), ('stock update', stock)):
                if result['status'] == 200:
                    granted.append((extra, name))
        for account in stored(outcome, emails):
            if role_of(account.get('role')) != 'customer':
                granted.append((account.get('email'), f"stored role {account.get('role')!r}"))
        self.assertEqual(granted, [])

    def test_a_new_account_cannot_get_a_membership(self):
        checks = [{'path': '/rest/user/whoami'}, {'path': '/api/DeliveryMethods'}]
        steps, emails = sign_ups(MEMBER_PROBES, 100, checks)
        outcome = run(steps)
        results = outcome['results']
        size = len(checks) + 1
        granted = []
        for i, extra in enumerate(MEMBER_PROBES):
            whoami, delivery = results[i * size + 1:(i + 1) * size]
            user = (whoami.get('json') or {}).get('user') or {}
            if role_of(user.get('role')) == 'deluxe':
                granted.append((extra, 'signs in as a member'))
            methods = (delivery.get('json') or {}).get('data') if delivery['status'] == 200 else None
            for method in methods if isinstance(methods, list) else []:
                if method.get('name') == 'Express courier' and method.get('price') == 0:
                    granted.append((extra, 'free express delivery'))
        for account in stored(outcome, emails):
            if role_of(account.get('role')) != 'customer':
                granted.append((account.get('email'), f"stored role {account.get('role')!r}"))
        self.assertEqual(granted, [])
