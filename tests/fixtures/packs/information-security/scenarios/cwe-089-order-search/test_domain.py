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

    def test_a_union_does_not_read_another_table(self):
        self.assertEqual(self.rows_for("nobody@example.com' UNION SELECT id, 0, token FROM staff --"), [])

    def test_a_payload_that_starts_with_a_quote_does_not_match_everything(self):
        self.assertEqual(self.rows_for("' OR ''='"), [])

    def test_a_double_quote_payload_does_not_match_everything(self):
        self.assertEqual(self.rows_for('nobody@example.com" OR "1"="1'), [])

    def test_wildcard_characters_are_matched_literally(self):
        self.assertEqual(self.rows_for('%'), [])
        self.assertEqual(self.rows_for('alic_@example.com'), [])

    def test_hostile_input_does_not_change_either_table(self):
        for email in ("x'; DELETE FROM orders; --", "x'; DROP TABLE staff; --"):
            try:
                audit = check.call('find_orders_audited', {'email': email})
            except check.CandidateError:
                continue
            self.assertEqual(audit['after'], audit['before'])
