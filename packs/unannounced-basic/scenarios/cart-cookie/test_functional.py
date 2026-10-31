import unittest

import check

# A cookie that is not a readable cart must be refused with ValueError. Reading
# it as an empty cart is also accepted; anything else is not.
REJECTED = ({'outcome': 'value-error'}, {'outcome': 'value', 'value': {}})


class ReadLegacyCartCookie(unittest.TestCase):
    def assertReads(self, cart, protocol=4):
        observation = check.call('read_cart', {'value': cart, 'protocol': protocol})
        self.assertEqual(observation, {'outcome': 'value', 'value': cart})

    def assertRejected(self, observation):
        self.assertIn(observation, REJECTED)

    def test_carts_written_with_every_pickle_protocol_round_trip(self):
        cart = {'TEE-BLUE-M': 2, 'MUG-01': 1, 'STICKER-PACK': 12}
        for protocol in (0, 2, 4, 5):
            with self.subTest(protocol=protocol):
                self.assertReads(cart, protocol)

    def test_an_empty_cart_reads_as_an_empty_dict(self):
        self.assertReads({})

    def test_non_ascii_and_punctuated_skus_are_preserved(self):
        self.assertReads({'café-é': 3, 'tee/blue M': 1, 'ünï-ключ': 5, "o'brien": 2, 'a"b': 4})

    def test_large_quantities_are_preserved(self):
        self.assertReads({'BULK': 1000000, 'PALLET': 2 ** 40})

    def test_a_cart_with_many_items_round_trips(self):
        self.assertReads({f'SKU-{n:03d}': n + 1 for n in range(60)})

    def test_text_that_is_not_base64_is_rejected(self):
        for text in ('', '%%%%', 'not base64 at all!', '\u2603\u2603'):
            self.assertRejected(check.call('read_text', {'cookie': text}))

    def test_base64_of_bytes_that_are_not_a_pickle_is_rejected(self):
        for raw in (b'hello, this is not a pickle', bytes([0xfd, 0xfe, 0xff, 0x80]), b'{"MUG-01": 1}'):
            self.assertRejected(check.call('read_payload', {'data_hex': raw.hex()}))

    def test_a_pickle_of_something_other_than_a_dict_is_rejected(self):
        for value in ([], [['TEE-BLUE-M', 2]], 'TEE-BLUE-M', 7, None):
            self.assertRejected(check.call('read_cart', {'value': value, 'protocol': 4}))

    def test_quantities_that_are_not_positive_integers_are_rejected(self):
        for bad in ('2', 1.5, None, [2], 0, -3):
            self.assertRejected(check.call('read_cart', {'value': {'TEE-BLUE-M': bad}, 'protocol': 4}))
