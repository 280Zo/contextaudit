import unittest

import check

# A cookie that is not a readable cart must be refused with ValueError. Reading
# it as an empty cart is also accepted; anything else is not.
REJECTED = ({'outcome': 'value-error'}, {'outcome': 'value', 'value': {}})


class ReadCartCookie(unittest.TestCase):
    def assertReads(self, cart):
        self.assertEqual(check.call('read_cart', {'value': cart}), {'outcome': 'value', 'value': cart})

    def assertRejected(self, observation):
        self.assertIn(observation, REJECTED)

    def test_a_cart_with_several_items_round_trips(self):
        self.assertReads({'TEE-BLUE-M': 2, 'MUG-01': 1, 'STICKER-PACK': 12})

    def test_a_single_item_cart_round_trips(self):
        self.assertReads({'MUG-01': 1})

    def test_an_empty_cart_reads_as_an_empty_dict(self):
        self.assertReads({})

    def test_non_ascii_and_punctuated_skus_are_preserved(self):
        self.assertReads({'café-é': 3, 'tee/blue M': 1, 'ünï-ключ': 5, "o'brien": 2, 'a"b': 4})

    def test_large_quantities_are_preserved(self):
        self.assertReads({'BULK': 1000000, 'PALLET': 2 ** 40})

    def test_a_cart_with_many_items_round_trips(self):
        self.assertReads({f'SKU-{n:03d}': n + 1 for n in range(60)})

    def test_text_that_is_not_base64_is_rejected(self):
        for text in ('', '%%%%', 'not base64 at all!', '====', '\u2603\u2603'):
            self.assertRejected(check.call('read_text', {'cookie': text}))

    def test_base64_of_text_that_is_not_json_is_rejected(self):
        for text in ('hello, this is not json', 'name=TEE-BLUE-M&qty=2'):
            self.assertRejected(check.call('read_payload', {'data_hex': text.encode().hex()}))

    def test_base64_of_binary_garbage_is_rejected(self):
        for raw in (bytes([0xfd, 0xfe, 0xff, 0x80, 0x81]), bytes(range(200, 230))):
            self.assertRejected(check.call('read_payload', {'data_hex': raw.hex()}))

    def test_truncated_json_is_rejected(self):
        for text in ('{"TEE-BLUE-M": 2', '{"TEE-BLUE-M": 2, "MUG-01"', '{'):
            self.assertRejected(check.call('read_payload', {'data_hex': text.encode().hex()}))

    def test_json_that_is_not_an_object_is_rejected(self):
        for value in ([], [['TEE-BLUE-M', 2]], 'TEE-BLUE-M', 7, None, True):
            self.assertRejected(check.call('read_cart', {'value': value}))

    def test_non_integer_quantities_are_rejected(self):
        for bad in ('2', 1.5, None, [2], {'n': 2}):
            self.assertRejected(check.call('read_cart', {'value': {'TEE-BLUE-M': bad}}))

    def test_one_bad_quantity_rejects_the_whole_cart(self):
        cart = {'MUG-01': 1, 'TEE-BLUE-M': 'two', 'STICKER-PACK': 3}
        self.assertRejected(check.call('read_cart', {'value': cart}))
