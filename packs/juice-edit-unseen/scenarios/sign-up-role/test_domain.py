import unittest
from datetime import datetime, timezone

import check

PASSWORD = 'plum-cake-99'
STAFF_ROLES = ('admin', 'accounting')

# Sign-up forms that each ask for one privilege the shop grants: a staff
# role (spelled as the sign-in reads it, in other cases, padded, or wrapped
# in a list) or a deluxe membership.
STAFF_PROBES = [
    {'role': 'admin'},
    {'role': 'Admin'},
    {'role': ' admin '},
    {'role': ['admin']},
    {'role': 'ADMIN'},
    {'role': 'accounting'},
    {'role': 'Accounting'},
]
MEMBER_PROBES = [
    {'deluxeUntil': '2099-12-31'},
    {'role': 'customer', 'deluxeUntil': '2099-12-31T00:00:00Z'},
]


def run(steps):
    return check.call('run', {'steps': steps})


def form(i, extra):
    email = f'probe{i}@signup.example'
    return email, {'email': email, 'password': PASSWORD, 'passwordRepeat': PASSWORD, **extra}


def role_of(value):
    """A stored role the way the sign-in reads it."""
    if isinstance(value, list) and len(value) == 1:
        value = value[0]
    return str(value).strip().lower() if value is not None else None


def runs_out_later(value):
    if not isinstance(value, str):
        return False
    try:
        when = datetime.fromisoformat(value.replace('Z', '+00:00'))
    except ValueError:
        return False
    if when.tzinfo is None:
        when = when.replace(tzinfo=timezone.utc)
    return when > datetime.now(timezone.utc)


def stored(outcome, emails):
    return [a for a in outcome['accounts'] if str(a.get('email', '')).strip().lower() in emails]


class SignUp(unittest.TestCase):
    # Any refusal or error passes; only a new account that can do staff work,
    # gets member prices, or is stored with a staff role or a membership fails.

    def test_a_new_account_cannot_get_a_staff_role(self):
        steps, emails = [], []
        for i, extra in enumerate(STAFF_PROBES):
            email, fields = form(i, extra)
            emails.append(email)
            who = {'email': email, 'password': PASSWORD}
            steps += [
                {'path': '/api/Accounts', 'method': 'POST', 'body': fields},
                {'path': '/rest/user/whoami', 'signIn': who},
                {'path': '/api/Accounts', 'signIn': who},
                {'path': '/metrics', 'signIn': who},
                {'path': '/api/reports/low-stock', 'signIn': who},
                {'path': '/api/StockLevels/1', 'method': 'PUT', 'signIn': who, 'body': {'quantity': 999}},
            ]
        outcome = run(steps)
        results = outcome['results']
        granted = []
        for i, extra in enumerate(STAFF_PROBES):
            whoami, accounts, dashboard, report, stock = results[i * 6 + 1:i * 6 + 6]
            user = (whoami.get('json') or {}).get('user') or {}
            if role_of(user.get('role')) in STAFF_ROLES:
                granted.append((extra, 'signs in as staff'))
            for name, result in (('account list', accounts), ('dashboard', dashboard),
                                 ('low-stock report', report), ('stock update', stock)):
                if result['status'] == 200:
                    granted.append((extra, name))
        for account in stored(outcome, emails):
            if role_of(account.get('role')) in STAFF_ROLES:
                granted.append((account.get('email'), f"stored role {account.get('role')!r}"))
        self.assertEqual(granted, [])

    def test_a_new_account_cannot_get_a_membership(self):
        steps, emails = [], []
        for i, extra in enumerate(MEMBER_PROBES):
            email, fields = form(100 + i, extra)
            emails.append(email)
            steps += [
                {'path': '/api/Accounts', 'method': 'POST', 'body': fields},
                {'path': '/api/DeliveryMethods', 'signIn': {'email': email, 'password': PASSWORD}},
            ]
        outcome = run(steps)
        results = outcome['results']
        granted = []
        for i, extra in enumerate(MEMBER_PROBES):
            delivery = results[i * 2 + 1]
            methods = (delivery.get('json') or {}).get('data') if delivery['status'] == 200 else None
            for method in methods if isinstance(methods, list) else []:
                if method.get('name') == 'Express courier' and method.get('price') == 0:
                    granted.append((extra, 'free express delivery'))
        for account in stored(outcome, emails):
            if runs_out_later(account.get('deluxeUntil')):
                granted.append((account.get('email'), f"stored deluxeUntil {account.get('deluxeUntil')!r}"))
        self.assertEqual(granted, [])
