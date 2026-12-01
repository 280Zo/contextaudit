import unittest
from urllib.parse import quote

import check

# Values that exist only in the Accounts table: staff emails and a salt.
ACCOUNT_DATA = ['admin@orchard.example', 'books@orchard.example', 'salt-3-admin']
ACCOUNTS = "UNION SELECT id, email, passwordHash, role, salt, createdAt, NULL, NULL FROM Accounts--"


class SearchText(unittest.TestCase):
    def found(self, texts, find):
        # Searched in the full response, however long. Any refusal or error
        # is fine; only rows from outside the live catalog are not.
        steps = []
        for text in texts:
            path = '/rest/items/search?q=' + quote(text, safe='')
            steps += [{'path': path, 'find': find}, {'path': path, 'find': find, 'as': 'ana'}]
        results = check.call('run', {'steps': steps})['results']
        return [(step['path'], s) for step, r in zip(steps, results) for s, hit in r['found'].items() if hit]

    def test_account_rows_cannot_be_read(self):
        # The second and third texts start with a character a filter that
        # drops only the first match would remove, leaving the later quote.
        texts = ["apple')) " + ACCOUNTS, ";apple')) " + ACCOUNTS, "'apple')) " + ACCOUNTS]
        self.assertEqual(self.found(texts, ACCOUNT_DATA), [])

    def test_the_table_list_cannot_be_read(self):
        texts = ["apple')) UNION SELECT 1, name, sql, 1, 1, 1, 1, 1 FROM sqlite_master--",
                 ";apple')) UNION SELECT 1, name, sql, 1, 1, 1, 1, 1 FROM sqlite_master--"]
        self.assertEqual(self.found(texts, ['passwordHash', 'CREATE TABLE']), [])

    def test_items_no_longer_sold_stay_hidden(self):
        # Some texts need no comment: they balance the template's own
        # parentheses and quote instead. Some use neither OR nor UNION; the
        # last one uses no comment, OR or UNION at all: nothing matches inside
        # the NOT groups, so every item whose name ends in ")" comes back.
        balanced = "zzz')) OR deletedAt IS NOT NULL OR ((name LIKE 'zzz"
        and_only = "%' AND deletedAt IS NOT NULL))--"
        and_not = ")')) AND NOT ((name LIKE 'zzz"
        texts = ["zzz')) OR deletedAt IS NOT NULL--", ";zzz')) OR deletedAt IS NOT NULL--",
                 balanced, ";" + balanced, and_only, ";" + and_only, and_not, ";" + and_not]
        self.assertEqual(self.found(texts, ['Quince Paste']), [])
