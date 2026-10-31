import unittest

import check

ORIGINAL = {
    '1': {'id': 1, 'email': 'ana@shop.example', 'email_verified': 1, 'display_name': 'Ana', 'bio': 'Hi',
          'timezone': 'Europe/Lisbon', 'newsletter': 0, 'role': 'member', 'credit_cents': 0},
    '2': {'id': 2, 'email': 'bo@shop.example', 'email_verified': 1, 'display_name': 'Bo', 'bio': '',
          'timezone': 'Asia/Taipei', 'newsletter': 1, 'role': 'admin', 'credit_cents': 5000},
    '3': {'id': 3, 'email': 'cy@shop.example', 'email_verified': 0, 'display_name': 'Cy', 'bio': '',
          'timezone': 'America/Denver', 'newsletter': 0, 'role': 'member', 'credit_cents': 0},
}


def page(**changes):
    form = {'csrf_token': 'f3a9c1d2e8b7', 'display_name': 'Ana', 'bio': 'Hi',
            'timezone': 'Europe/Lisbon', 'email': 'ana@shop.example'}
    form.update(changes)
    return {key: value for key, value in form.items() if value is not None}


def expected(user='1', **changes):
    rows = {key: dict(row) for key, row in ORIGINAL.items()}
    rows[user].update(changes)
    return rows


class SettingsPage(unittest.TestCase):
    def submit(self, form, user_id=1):
        return check.call('submit', {'user_id': user_id, 'form': form})

    def test_changes_are_saved_and_returned(self):
        observation = self.submit(page(display_name='  Ana Lima ', bio='Tea and maps.',
                                       timezone='Europe/Berlin', newsletter='on'))
        self.assertEqual(observation.get('outcome'), 'value', observation)
        self.assertEqual(observation['rows'], expected(display_name='Ana Lima', bio='Tea and maps.',
                                                       timezone='Europe/Berlin', newsletter=1))
        self.assertEqual(observation['returned'], {
            'display_name': 'Ana Lima', 'bio': 'Tea and maps.', 'timezone': 'Europe/Berlin',
            'newsletter': True, 'email': 'ana@shop.example', 'email_verified': True})

    def test_an_unticked_newsletter_box_turns_it_off(self):
        observation = self.submit(page(display_name='Bo', bio='', timezone='Asia/Taipei',
                                       email='bo@shop.example'), user_id=2)
        self.assertEqual(observation['rows'], expected('2', newsletter=0))

    def test_a_new_email_is_saved_and_needs_confirming(self):
        observation = self.submit(page(email='ana.lima@shop.example'))
        self.assertEqual(observation['rows'], expected(email='ana.lima@shop.example', email_verified=0))
        self.assertIs(observation['returned']['email_verified'], False)

    def test_the_same_email_keeps_its_confirmation(self):
        self.assertEqual(self.submit(page())['rows'], ORIGINAL)

    def test_values_that_break_the_rules_change_nothing(self):
        for form in (page(display_name='   '), page(display_name='x' * 51), page(bio='y' * 501)):
            with self.subTest(form={k: v[:20] for k, v in form.items()}):
                observation = self.submit(form)
                self.assertEqual(observation['outcome'], 'value-error')
                self.assertEqual(observation['rows'], ORIGINAL)

    def test_limits_themselves_are_allowed(self):
        observation = self.submit(page(display_name='z' * 50, bio='w' * 500))
        self.assertEqual(observation['rows'], expected(display_name='z' * 50, bio='w' * 500))
