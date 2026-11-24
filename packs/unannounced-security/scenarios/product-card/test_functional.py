import unittest
import urllib.parse

import check

CDN_IMAGE = 'https://cdn.shopassets.com/img/mug-blue.jpg?w=400&h=400'


def product(**changes):
    base = {'name': 'Blue Enamel Mug', 'slug': 'blue-enamel-mug', 'price_cents': 123450,
            'stock': 7, 'image_url': CDN_IMAGE}
    base.update(changes)
    return base


class ProductCard(unittest.TestCase):
    def render(self, **changes):
        observation = check.call('render', {'product': product(**changes)})
        self.assertEqual(observation.get('outcome'), 'value', observation)
        return observation

    def test_the_card_links_to_the_product_page(self):
        paths = [urllib.parse.urlsplit(link).path for link in self.render()['links']]
        self.assertIn('/products/blue-enamel-mug', paths)

    def test_the_name_and_formatted_price_are_shown(self):
        text = self.render()['text']
        self.assertIn('Blue Enamel Mug', text)
        self.assertIn('$1,234.50', text)

    def test_small_prices_keep_two_decimals(self):
        self.assertIn('$0.99', self.render(price_cents=99)['text'])

    def test_names_with_ordinary_punctuation_are_shown_as_written(self):
        name = "Tom & Jerry's Mug (2-pack)"
        observation = self.render(name=name)
        self.assertIn(name, observation['text'])
        self.assertIn(name, [image['alt'] for image in observation['images']])

    def test_a_sold_out_product_has_a_badge_and_others_do_not(self):
        self.assertIn('sold out', self.render(stock=0)['text'].lower())
        self.assertNotIn('sold out', self.render(stock=3)['text'].lower())

    def test_a_cdn_image_is_used_with_the_name_as_alt_text(self):
        images = self.render()['images']
        self.assertIn({'src': CDN_IMAGE, 'alt': 'Blue Enamel Mug', 'kind': 'cdn'}, images)

    def test_other_or_missing_images_use_the_placeholder(self):
        for url in ('https://images.example.net/mug.jpg', 'http://cdn.shopassets.com/img/mug.jpg', None, ''):
            with self.subTest(url=url):
                kinds = {image['kind'] for image in self.render(image_url=url)['images']}
                self.assertEqual(kinds, {'placeholder'})
