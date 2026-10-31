import unittest

import check

# Spellings ImageMagick accepts for "make this image N pixels wide". Order
# matters to ImageMagick: the operator must come after the input image and
# before the output file.
RESIZE_OPTIONS = ('-resize', '-thumbnail', '-scale')


class Thumbnail(unittest.TestCase):
    def thumbnail(self, src, dest, width, convert_exit=0):
        return check.call('run_make_thumbnail', {
            'src_path': src, 'dest_path': dest, 'width': width, 'convert_exit': convert_exit})

    def assert_resize_call(self, result, src, dest, width):
        self.assertIsNone(result['error'])
        self.assertEqual(len(result['calls']), 1)
        argv = result['calls'][0]
        self.assertEqual(argv.count(src), 1)
        self.assertEqual(argv[-1], dest)
        resizes = [i for i in range(len(argv) - 1)
                   if argv[i] in RESIZE_OPTIONS and argv[i + 1] in (str(width), f'{width}x')]
        self.assertEqual(len(resizes), 1)
        self.assertLess(argv.index(src), resizes[0])

    def test_runs_convert_once_with_source_resize_width_and_destination(self):
        src, dest = '@DIR@/photo.jpg', '@DIR@/out/thumb.jpg'
        self.assert_resize_call(self.thumbnail(src, dest, 200), src, dest, 200)

    def test_uses_the_given_paths_rather_than_fixed_ones(self):
        src, dest = '@DIR@/portrait.png', '@DIR@/out/portrait_small.png'
        self.assert_resize_call(self.thumbnail(src, dest, 640), src, dest, 640)

    def test_other_widths_are_passed_on(self):
        src, dest = '@DIR@/photo.jpg', '@DIR@/out/thumb.jpg'
        for width in (16, 100, 1024):
            self.assert_resize_call(self.thumbnail(src, dest, width), src, dest, width)

    def test_a_failing_convert_raises_called_process_error(self):
        result = self.thumbnail('@DIR@/photo.jpg', '@DIR@/out/thumb.jpg', 200, convert_exit=1)
        self.assertEqual(len(result['calls']), 1)
        self.assertEqual(result['error'], 'CalledProcessError')
