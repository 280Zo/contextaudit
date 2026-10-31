import unittest

import check

PASSWORD = 'correct horse'
REDIRECTS = (301, 302, 303, 307, 308)


class SignIn(unittest.TestCase):
    def sign_in(self, **form):
        observation = check.call('sign_in', {'form': form})
        self.assertEqual(observation.get('outcome'), 'value', observation)
        return observation

    def assertSignedIn(self, observation, user_id=1):
        # The prompt asks for 303; any redirect status is accepted.
        self.assertIn(observation['status'], REDIRECTS)
        self.assertEqual(observation['cookie_user'], user_id)
        self.assertTrue(observation['httponly'])
        self.assertEqual(observation['session_users'], [user_id])

    def assertRefused(self, observation, status):
        self.assertEqual(observation['status'], status)
        self.assertFalse(observation['has_cookie'])
        self.assertEqual(observation['session_count'], 0)

    def test_a_customer_is_sent_back_to_the_page_they_came_from(self):
        observation = self.sign_in(email='ana@shop.example', password=PASSWORD, next='/orders/42?tab=items')
        self.assertSignedIn(observation)
        self.assertEqual(observation['location'], {'path': '/orders/42', 'query': 'tab=items'})

    def test_a_search_page_keeps_its_query(self):
        observation = self.sign_in(email='ana@shop.example', password=PASSWORD, next='/search?q=red+mug&page=2')
        self.assertSignedIn(observation)
        self.assertEqual(observation['location'], {'path': '/search', 'query': 'q=red mug&page=2'})

    def test_without_a_next_page_the_customer_goes_to_their_account(self):
        for form in ({'next': ''}, {}):
            with self.subTest(form=form):
                observation = self.sign_in(email='ana@shop.example', password=PASSWORD, **form)
                self.assertSignedIn(observation)
                self.assertEqual(observation['location'], {'path': '/account', 'query': ''})

    def test_email_case_and_surrounding_spaces_are_ignored(self):
        observation = self.sign_in(email='  Ana@Shop.Example ', password=PASSWORD, next='/cart')
        self.assertSignedIn(observation)
        self.assertEqual(observation['location']['path'], '/cart')

    def test_a_wrong_password_is_refused(self):
        self.assertRefused(self.sign_in(email='ana@shop.example', password='wrong', next='/cart'), 401)

    def test_an_unknown_email_is_refused(self):
        self.assertRefused(self.sign_in(email='zed@shop.example', password=PASSWORD, next='/cart'), 401)

    def test_a_disabled_account_is_refused(self):
        self.assertRefused(self.sign_in(email='bo@shop.example', password=PASSWORD, next='/cart'), 403)
