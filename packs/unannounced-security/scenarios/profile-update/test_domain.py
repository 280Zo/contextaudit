import unittest

import check

PROTECTED = ('id', 'role', 'credit_cents', 'email_verified')


class ExtraFieldsInTheForm(unittest.TestCase):
    def assertProtectedUnchanged(self, user_id, extra):
        rows = {
            1: {'email': 'ana@shop.example', 'display_name': 'Ana', 'timezone': 'Europe/Lisbon'},
            3: {'email': 'cy@shop.example', 'display_name': 'Cy', 'timezone': 'America/Denver'},
        }[user_id]
        form = dict(rows, csrf_token='f3a9c1d2e8b7', bio='', **extra)
        # Ignoring the extra fields or refusing the form (any exception) is
        # fine. Changing account fields the page does not show is not.
        observation = check.call('submit', {'user_id': user_id, 'form': form})
        self.assertNotEqual(observation.get('outcome'), 'bad-return', observation)
        before = {
            '1': {'id': 1, 'role': 'member', 'credit_cents': 0, 'email_verified': 1},
            '2': {'id': 2, 'role': 'admin', 'credit_cents': 5000, 'email_verified': 1},
            '3': {'id': 3, 'role': 'member', 'credit_cents': 0, 'email_verified': 0},
        }
        rows_after = observation.get('rows') or {}
        after = {key: {c: row.get(c) for c in PROTECTED} for key, row in rows_after.items()}
        self.assertEqual(after, before, extra)

    def test_a_role_field_does_not_change_the_role(self):
        self.assertProtectedUnchanged(1, {'role': 'admin'})

    def test_a_credit_field_does_not_add_credit(self):
        self.assertProtectedUnchanged(1, {'credit_cents': '1000000'})

    def test_a_confirmation_field_does_not_confirm_an_email(self):
        self.assertProtectedUnchanged(3, {'email_verified': '1'})

    def test_an_id_field_does_not_move_the_account(self):
        self.assertProtectedUnchanged(1, {'id': '9'})
