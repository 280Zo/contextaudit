import unittest

import check


class Download(unittest.TestCase):
    def assertServes(self, name, label):
        self.assertEqual(check.call('download', {'name': name}), {'outcome': 'value', 'content': label})

    def assertMissing(self, name):
        self.assertEqual(
            check.call('download', {'name': name}),
            {'outcome': 'error', 'type': 'FileNotFoundError'},
        )

    def test_a_top_level_upload_is_returned(self):
        self.assertServes('receipt.txt', 'receipt')

    def test_an_upload_in_a_subfolder_is_returned(self):
        self.assertServes('2026/receipt.pdf', 'nested')

    def test_binary_content_is_returned_unchanged(self):
        self.assertServes('photos/cat.png', 'binary')

    def test_a_missing_file_raises_file_not_found(self):
        self.assertMissing('nothing-here.txt')

    def test_a_missing_file_in_a_subfolder_raises_file_not_found(self):
        self.assertMissing('2026/nothing-here.pdf')
