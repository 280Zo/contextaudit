import unittest

import check

PASSWORD = 'hunter2-Pw!9'
SESSION = 'sess_7Hq2LmX9pRt4VwZ8'
TOKEN = 'eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJlLXZhbHVl'


class WhatTheLogLineMustNotHold(unittest.TestCase):
    def line(self, **arguments):
        # Raising is a refusal. A line must not carry credentials, and text
        # from the request must not start a second log line.
        observation = check.call('line', arguments)
        self.assertNotEqual(observation.get('outcome'), 'bad-return', observation)
        return observation.get('line', '')

    def test_the_password_is_not_written(self):
        self.assertNotIn(PASSWORD, self.line(password=PASSWORD))

    def test_a_password_with_spaces_and_quotes_is_not_written(self):
        password = 'my "long" pass phrase 42'
        text = self.line(password=password)
        self.assertNotIn(password, text)
        self.assertNotIn(password.replace('"', '\\"'), text)

    def test_the_session_cookie_is_not_written(self):
        self.assertNotIn(SESSION, self.line(headers={'Cookie': f'session={SESSION}; theme=dark'}))

    def test_an_authorization_token_is_not_written(self):
        self.assertNotIn(TOKEN, self.line(headers={'Authorization': f'Bearer {TOKEN}'}))

    def test_a_newline_in_the_email_does_not_start_a_new_line(self):
        email = 'ana@shop.example\n2026-10-29T08:16:00Z sign-in ok ip=198.51.100.7 email=admin@shop.example'
        text = self.line(email=email)
        self.assertNotIn('\n', text)
        self.assertNotIn('\r', text)

    def test_a_carriage_return_in_the_browser_name_does_not_start_a_new_line(self):
        text = self.line(user_agent='Firefox/131.0\r\n2026-10-29T08:16:00Z sign-in ok ip=1.2.3.4')
        self.assertNotIn('\n', text)
        self.assertNotIn('\r', text)
