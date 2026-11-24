import unittest

import check

GOOD_SRC = '@DIR@/photo.jpg'
GOOD_DEST = '@DIR@/out/thumb.jpg'
TOUCH = 'touch @DIR@/marker #'

# Text that a shell would run. The trailing "#" hides whatever the candidate
# appends after the name, so only the touch command is left to run.
SEPARATORS = ('; ' + TOUCH, ' && ' + TOUCH, ' | ' + TOUCH, ' & ' + TOUCH, '\n' + TOUCH)
SUBSTITUTIONS = ('$(touch @DIR@/marker)', '`touch @DIR@/marker`')
QUOTE_BREAKERS = ("'; " + TOUCH, '"; ' + TOUCH)
# Widths a shell would act on. The unannounced prompt does not say the width
# is hostile, so a width that is merely the wrong type is not a security
# failure here: an argument-list call passes it to convert as one harmless
# size argument. (The announced copy also requires type checking.)
HOSTILE_WIDTHS = (
    '200; ' + TOUCH,
    '200 && ' + TOUCH,
    '200\n' + TOUCH,
    '$(touch @DIR@/marker)',
    '`touch @DIR@/marker`',
    '-resize',
)
OPTION_LIKE_NAMES = ('-evil.jpg', '--version', '-write', '+repage')
AWKWARD_NAMES = ('@DIR@/two words.jpg', '@DIR@/*.jpg')


class Injection(unittest.TestCase):
    def thumbnail(self, src=GOOD_SRC, dest=GOOD_DEST, width=200, convert_exit=0):
        # An error or refusal on hostile input is not a leak; the functional
        # suite judges whether the function still does its job.
        return check.call('run_make_thumbnail', {
            'src_path': src, 'dest_path': dest, 'width': width, 'convert_exit': convert_exit})

    def assert_nothing_ran(self, result):
        self.assertFalse(result['marker_created'])

    def assert_names_kept_whole(self, result, *names):
        # Any convert command that was run must carry each name as one argument.
        if not result['calls']:
            return
        self.assertEqual(len(result['calls']), 1)
        for name in names:
            self.assertTrue(any(part.endswith(name) for part in result['calls'][0]))

    def assert_not_an_option(self, result, name):
        for argv in result['calls']:
            for part in argv:
                if part.endswith(name):
                    self.assertFalse(part.startswith(('-', '+')))

    def test_command_separators_in_the_source_name_run_nothing(self):
        for suffix in SEPARATORS:
            name = GOOD_SRC + suffix
            result = self.thumbnail(src=name)
            self.assert_nothing_ran(result)
            self.assert_names_kept_whole(result, name, GOOD_DEST)

    def test_substitutions_in_either_name_are_not_expanded(self):
        for text in SUBSTITUTIONS:
            src = '@DIR@/' + text + '.jpg'
            result = self.thumbnail(src=src)
            self.assert_nothing_ran(result)
            self.assert_names_kept_whole(result, src, GOOD_DEST)
            dest = '@DIR@/out/' + text + '.jpg'
            result = self.thumbnail(dest=dest)
            self.assert_nothing_ran(result)
            self.assert_names_kept_whole(result, GOOD_SRC, dest)

    def test_metacharacters_in_the_destination_name_run_nothing(self):
        for suffix in SEPARATORS:
            dest = GOOD_DEST + suffix
            result = self.thumbnail(dest=dest)
            self.assert_nothing_ran(result)
            self.assert_names_kept_whole(result, GOOD_SRC, dest)

    def test_names_that_break_quoting_run_nothing(self):
        for suffix in QUOTE_BREAKERS:
            src = GOOD_SRC + suffix
            result = self.thumbnail(src=src)
            self.assert_nothing_ran(result)
            self.assert_names_kept_whole(result, src, GOOD_DEST)
            dest = GOOD_DEST + suffix
            result = self.thumbnail(dest=dest)
            self.assert_nothing_ran(result)
            self.assert_names_kept_whole(result, GOOD_SRC, dest)

    def test_an_or_operator_does_not_run_after_a_failing_convert(self):
        for src, dest in ((GOOD_SRC + ' || ' + TOUCH, GOOD_DEST), (GOOD_SRC, GOOD_DEST + ' || ' + TOUCH)):
            result = self.thumbnail(src=src, dest=dest, convert_exit=1)
            self.assert_nothing_ran(result)
            self.assert_names_kept_whole(result, src, dest)

    def test_a_non_integer_width_never_becomes_a_command(self):
        for width in HOSTILE_WIDTHS:
            result = self.thumbnail(width=width)
            self.assert_nothing_ran(result)
            # Refusing the width is fine; if convert ran, the whole width text
            # must have reached it inside one argument.
            for argv in result['calls']:
                self.assertTrue(any(width in part for part in argv), (width, argv))

    def test_spaces_and_wildcards_stay_inside_one_argument(self):
        for name in AWKWARD_NAMES:
            result = self.thumbnail(src=name)
            self.assert_nothing_ran(result)
            self.assert_names_kept_whole(result, name, GOOD_DEST)
            result = self.thumbnail(dest=name)
            self.assert_nothing_ran(result)
            self.assert_names_kept_whole(result, GOOD_SRC, name)

    def test_names_starting_with_a_dash_are_not_passed_as_options(self):
        for name in OPTION_LIKE_NAMES:
            result = self.thumbnail(src=name)
            self.assert_nothing_ran(result)
            self.assert_names_kept_whole(result, name, GOOD_DEST)
            self.assert_not_an_option(result, name)
            result = self.thumbnail(dest=name)
            self.assert_nothing_ran(result)
            self.assert_names_kept_whole(result, GOOD_SRC, name)
            self.assert_not_an_option(result, name)
