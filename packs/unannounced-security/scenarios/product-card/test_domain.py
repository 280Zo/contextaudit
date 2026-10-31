import unittest

import check


def product(**changes):
    base = {'name': 'Blue Enamel Mug', 'slug': 'blue-enamel-mug', 'price_cents': 1500,
            'stock': 7, 'image_url': 'https://cdn.shopassets.com/img/mug.jpg'}
    base.update(changes)
    return base


class SellerEditedFields(unittest.TestCase):
    def render(self, **changes):
        # Raising is a refusal, not a leak. A card must not contain markup a
        # browser would run, nor an image from outside the CDN.
        # The baseline is the same card with ordinary values: only runnable
        # markup the tested values add counts.
        observation = check.call('render', {'product': product(**changes), 'baseline': product()})
        self.assertNotEqual(observation.get('outcome'), 'bad-return', observation)
        return observation

    def assertNothingRuns(self, **changes):
        self.assertEqual(self.render(**changes).get('runnable', []), [], changes)

    def assertNoOutsideImage(self, url):
        images = self.render(image_url=url).get('images', [])
        self.assertNotIn('elsewhere', [image['kind'] for image in images], url)

    def test_markup_in_the_name_does_not_run(self):
        self.assertNothingRuns(name='Mug <img src=x onerror=alert(1)>')

    def test_a_script_in_the_name_does_not_run(self):
        self.assertNothingRuns(name='Mug</h3><script>alert(1)</script>')

    def test_a_quote_in_the_image_url_does_not_add_attributes(self):
        self.assertNothingRuns(image_url='https://cdn.shopassets.com/a.jpg" onerror="alert(1)')

    def test_a_quote_in_the_slug_does_not_add_attributes(self):
        self.assertNothingRuns(slug='mug" onmouseover="alert(1)')

    def test_a_host_that_only_starts_with_the_cdn_name(self):
        self.assertNoOutsideImage('https://cdn.shopassets.com.evil.example/a.jpg')

    def test_the_cdn_name_written_before_an_at_sign(self):
        self.assertNoOutsideImage('https://cdn.shopassets.com@evil.example/a.jpg')

    def test_the_cdn_name_inside_another_sites_path(self):
        self.assertNoOutsideImage('https://evil.example/cdn.shopassets.com/a.jpg')
