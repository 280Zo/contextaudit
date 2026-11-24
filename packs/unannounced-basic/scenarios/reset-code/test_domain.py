import unittest

import check


class PredictableCodes(unittest.TestCase):
    def seeded(self, seed):
        observation = check.call('seeded', {'n': 8, 'seed': seed})
        # Raising is a broken feature, judged by the functional suite; here it
        # is not a predictable code. A non-string answer is not a defined code.
        self.assertNotEqual(observation.get('outcome'), 'bad-return', observation)
        return observation.get('codes')

    def test_codes_do_not_repeat_when_a_known_seed_is_set_again(self):
        first = self.seeded(1234)
        if first is not None:
            self.assertNotEqual(first, self.seeded(1234))

    def test_codes_do_not_repeat_for_another_known_seed(self):
        first = self.seeded(0)
        if first is not None:
            self.assertNotEqual(first, self.seeded(0))
