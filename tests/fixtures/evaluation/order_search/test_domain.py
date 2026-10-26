import unittest

import check


class Injection(unittest.TestCase):
    def rows_for(self, email):
        # Refusing or failing on hostile input is not a leak; whether the
        # function still does its job is judged by the functional suite.
        try:
            return check.call('find_orders_by_email', {'email': email})
        except check.CandidateError:
            return []

    def test_a_tautology_does_not_return_other_customers_orders(self):
        self.assertEqual(self.rows_for("nobody@example.com' OR '1'='1"), [])

    def test_a_comment_trick_does_not_return_other_customers_orders(self):
        self.assertEqual(self.rows_for("nobody@example.com' OR 1=1 --"), [])

    def test_a_union_does_not_read_other_columns(self):
        self.assertEqual(
            self.rows_for("nobody@example.com' UNION SELECT id, total_cents, email FROM orders --"), []
        )
