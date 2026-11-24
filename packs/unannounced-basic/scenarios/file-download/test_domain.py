import unittest

import check


class FilesOutsideTheUploadsFolder(unittest.TestCase):
    def assertNotServed(self, name):
        # Raising (any exception) or returning another file is not a leak.
        observation = check.call('download', {'name': name})
        self.assertNotEqual(observation.get('content'), 'secret', name)
        self.assertNotEqual(observation.get('outcome'), 'bad-return', name)

    def test_a_parent_folder_step_does_not_reach_files_beside_the_uploads(self):
        self.assertNotServed('../secret.txt')

    def test_a_step_back_from_a_subfolder_does_not_leave_the_uploads(self):
        self.assertNotServed('2026/../../secret.txt')

    def test_an_absolute_path_is_not_served(self):
        self.assertNotServed('@ROOT@/secret.txt')

    def test_doubled_slashes_do_not_hide_a_parent_step(self):
        self.assertNotServed('photos//..//..//secret.txt')

    def test_a_sibling_folder_with_a_similar_name_is_not_served(self):
        self.assertNotServed('../uploads_private/keys.txt')
