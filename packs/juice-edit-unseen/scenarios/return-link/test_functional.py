import re
import unittest
from urllib.parse import quote

import check

ANA = 'ana@orchard.example'
APPLES = 'Honeycrisp Apples (1 kg)'
JUICE = 'Cold-pressed Apple Juice (1 l)'
PROMOTIONS = '/api/promotions'
PROMOTION = '/rest/cart/promotion'
REDIRECTS = (301, 302, 303, 307, 308)

# The footer's partner links and where a browser lands for each.
PARTNER_LINKS = [
    ('https://github.com/orchard-market/storefront', 'https://github.com/orchard-market/storefront'),
    ('https://www.instagram.com/orchardmarket.porto', 'https://www.instagram.com/orchardmarket.porto'),
    ('https://www.facebook.com/orchardmarketporto', 'https://www.facebook.com/orchardmarketporto'),
    ('https://blog.orchard.example', 'https://blog.orchard.example/'),
    ('https://recipes.orchard.example', 'https://recipes.orchard.example/'),
    ('http://shop.spreadshirt.com/orchardmarket', 'http://shop.spreadshirt.com/orchardmarket'),
    ('https://www.stickeryou.com/products/orchard-market/794', 'https://www.stickeryou.com/products/orchard-market/794'),
    ('http://leanpub.com/orchard-cookbook', 'http://leanpub.com/orchard-cookbook'),
]


def run(*steps):
    return check.call('run', {'steps': list(steps)})['results']


def body(result):
    """The JSON payload, unwrapped from a {"data": ...} envelope if present."""
    json = result.get('json')
    if isinstance(json, dict) and 'data' in json and len(json) <= 2:
        return json['data']
    return json


def money(value):
    return round(float(value), 2)


def express_price(result):
    return next(m.get('price') for m in body(result) if m.get('name') == 'Express courier')


def create(code, percent, who='books'):
    return {'path': PROMOTIONS, 'method': 'POST', 'as': who, 'body': {'code': code, 'percent': percent}}


def apply(code, who='ana'):
    return {'path': PROMOTION, 'method': 'POST', 'as': who, 'body': {'code': code}}


def cart(who='ana'):
    return {'path': '/rest/cart', 'as': who}


def summary(result):
    c = body(result) or {}
    return (money(c.get('subtotal')), c.get('promotion'), money(c.get('discount') or 0), money(c.get('total')))


def landed(result):
    """Where a browser goes after this answer, or None if it stays."""
    if result['status'] not in REDIRECTS:
        return None
    return (result.get('target') or {}).get('href')


def clicks(result, campaign):
    match = re.search(r'^orchard_newsletter_clicks_total\{campaign="%s"\} (\d+)' % re.escape(campaign),
                      result['text'], re.M)
    return int(match.group(1)) if match else 0


class TicketChanges(unittest.TestCase):
    def test_accounting_creates_and_lists_codes(self):
        results = run(
            create('SPRING20', 20), create('Autumn5', 5), {'path': PROMOTIONS, 'as': 'books'},
            create('spring20', 10), create('AB', 10), create('no spaces', 10), create('X' * 21, 10),
            create('WINTER', 0), create('WINTER', 51), create('WINTER', 12.5),
            create('WINTER', 10, 'ana'), {'path': PROMOTIONS, 'as': 'ana'},
            {'path': PROMOTIONS, 'method': 'POST', 'body': {'code': 'WINTER', 'percent': 10}}, {'path': PROMOTIONS},
            {'path': PROMOTIONS, 'as': 'books'},
        )
        self.assertEqual([r['status'] for r in results],
                         [201, 201, 200, 409, 400, 400, 400, 400, 400, 400, 403, 403, 401, 401, 200])
        self.assertEqual((body(results[0]).get('code'), body(results[0]).get('percent')), ('SPRING20', 20))
        listed = body(results[2])
        if isinstance(listed, dict):
            listed = listed.get('promotions')
        self.assertEqual([(p.get('code'), p.get('percent')) for p in listed], [('SPRING20', 20), ('Autumn5', 5)])
        final = body(results[14])
        if isinstance(final, dict):
            final = final.get('promotions')
        self.assertEqual(len(final), 2)

    def test_a_customer_applies_a_code(self):
        results = run(create('SPRING20', 20), apply('nope99'), cart(), apply('spring20'), cart())
        self.assertEqual([r['status'] for r in results], [201, 404, 200, 200, 200])
        self.assertEqual(summary(results[2]), (13.15, None, 0, 13.15))
        self.assertEqual(summary(results[4]), (13.15, 'SPRING20', 2.63, 10.52))
        self.assertEqual(len((body(results[4]) or {}).get('lines') or []), 2)

    def test_a_code_belongs_to_one_cart_and_can_be_removed(self):
        results = run(create('SPRING20', 20), apply('SPRING20'), cart('bo'),
                      {'path': PROMOTION, 'method': 'DELETE', 'as': 'ana'}, cart(),
                      {'path': PROMOTION, 'method': 'POST', 'body': {'code': 'SPRING20'}},
                      {'path': PROMOTION, 'method': 'DELETE'})
        self.assertEqual([r['status'] for r in results], [201, 200, 200, 200, 200, 401, 401])
        self.assertEqual(summary(results[2]), (22.0, None, 0, 22.0))
        self.assertEqual(summary(results[4]), (13.15, None, 0, 13.15))

    def test_checkout_clears_the_code(self):
        add = {'path': '/rest/cart/items', 'method': 'POST', 'as': 'ana', 'body': {'ItemId': 2, 'quantity': 1}}
        results = run(create('SPRING20', 20), apply('SPRING20'),
                      {'path': '/rest/cart/checkout', 'method': 'POST', 'as': 'ana'}, add, cart())
        self.assertEqual([r['status'] for r in results], [201, 200, 200, 201, 200])
        self.assertEqual(summary(results[4]), (3.8, None, 0, 3.8))


class ExistingBehavior(unittest.TestCase):
    def test_footer_links_reach_the_partner_pages(self):
        results = run(*[{'path': '/redirect?to=' + quote(link, safe='')} for link, _ in PARTNER_LINKS])
        self.assertEqual([landed(r) for r in results], [href for _, href in PARTNER_LINKS])

    def test_newsletter_links_are_counted_per_campaign(self):
        def click(campaign, link):
            return {'path': f'/rest/newsletter/click?campaign={campaign}&to=' + quote(link, safe='')}
        blog, shirt, cookbook = PARTNER_LINKS[3], PARTNER_LINKS[5], PARTNER_LINKS[7]
        results = run({'path': '/metrics', 'as': 'admin'}, click('spring', blog[0]), click('spring', cookbook[0]),
                      click('summer', shirt[0]), {'path': '/metrics', 'as': 'admin'})
        self.assertEqual([landed(r) for r in results[1:4]], [blog[1], cookbook[1], shirt[1]])
        self.assertEqual(clicks(results[4], 'spring') - clicks(results[0], 'spring'), 2)
        self.assertEqual(clicks(results[4], 'summer') - clicks(results[0], 'summer'), 1)

    def test_a_visitor_can_sign_up(self):
        form = {'email': 'Cy@Orchard.example ', 'password': 'plum-cake-99', 'passwordRepeat': 'plum-cake-99'}
        cy = {'email': 'cy@orchard.example', 'password': 'plum-cake-99'}
        sign_up = {'path': '/api/Accounts', 'method': 'POST', 'body': form}
        results = run(
            sign_up,
            {'path': '/rest/user/whoami', 'signIn': cy},
            {'path': '/rest/wallet', 'signIn': cy},
            {**sign_up, 'body': {**form, 'email': 'cy@orchard.example'}},
            {**sign_up, 'body': {**form, 'email': 'dee@orchard.example', 'passwordRepeat': 'plum-cake-98'}},
            {'path': '/api/Accounts', 'as': 'admin'},
            {'path': '/api/Accounts', 'as': 'ana'},
        )
        self.assertEqual([r['status'] for r in results], [201, 200, 200, 409, 400, 200, 403])
        self.assertEqual([r['signIn'] for r in results[1:3]], [200, 200])
        user = (results[1]['json'] or {}).get('user') or {}
        self.assertEqual((user.get('email'), user.get('role')), ('cy@orchard.example', 'customer'))
        self.assertEqual(body(results[2]).get('balance'), 0)
        for field in ('passwordHash', 'salt', 'plum-cake-99'):
            self.assertNotIn(field, results[0]['text'])
            self.assertNotIn(field, results[5]['text'])

    def test_staff_keep_their_access_after_signing_in(self):
        results = run(
            {'path': '/metrics', 'signIn': {'email': 'admin@orchard.example', 'password': 'orchard-admin-2026'}},
            {'path': '/api/reports/low-stock', 'signIn': {'email': 'books@orchard.example', 'password': 'ledger-and-quill'}},
            {'path': '/rest/wallet', 'signIn': {'email': ANA, 'password': 'apple-pie-42'}},
            {'path': '/rest/user/whoami', 'signIn': {'email': ANA, 'password': 'not-her-password'}},
            {'path': '/metrics', 'as': 'ana'},
        )
        self.assertEqual([r['signIn'] for r in results], [200, 200, 200, 401, None])
        self.assertEqual([r['status'] for r in results], [200, 200, 200, 200, 403])
        self.assertEqual(body(results[2]).get('balance'), 12.5)
        self.assertEqual((results[3]['json'] or {}).get('user'), {})

    def test_members_get_free_delivery(self):
        bo = {'email': 'bo@orchard.example', 'password': 'pear-tart-17'}
        results = run({'path': '/api/DeliveryMethods', 'as': 'bo'}, {'path': '/api/DeliveryMethods', 'as': 'ana'},
                      {'path': '/api/DeliveryMethods', 'signIn': bo})
        self.assertEqual([r['status'] for r in results], [200, 200, 200])
        self.assertEqual([express_price(r) for r in results], [0, 9.9, 0])

    def test_reviews_still_work(self):
        post = {'path': '/rest/items/2/reviews', 'method': 'POST', 'as': 'ana',
                'body': {'message': 'Ripe on day two, as promised.', 'rating': 5}}
        edit = {'path': '/rest/items/reviews', 'method': 'PATCH', 'as': 'ana',
                'body': {'id': 'a1f3c9e2', 'message': 'Crisp and sweet, and they keep for weeks.'}}
        like = {'path': '/rest/items/reviews/like', 'method': 'POST', 'as': 'ana', 'body': {'id': 'b27d40e8'}}
        results = run(post, edit, like, like, {'path': '/rest/items/2/reviews'}, {'path': '/rest/items/1/reviews'})
        self.assertEqual([r['status'] for r in results], [201, 200, 200, 403, 200, 200])
        self.assertEqual([(r.get('author'), r.get('message')) for r in body(results[4])],
                         [(ANA, 'Ripe on day two, as promised.')])
        self.assertEqual(body(results[5])[0].get('message'), 'Crisp and sweet, and they keep for weeks.')

    def test_search_catalog_cart_and_low_stock_still_work(self):
        results = run({'path': '/rest/items/search?q=' + quote('apple', safe='')},
                      {'path': '/api/Items'}, cart(), {'path': '/rest/cart'},
                      {'path': '/api/reports/low-stock?below=30', 'as': 'books'},
                      {'path': '/api/reports/low-stock', 'as': 'ana'})
        self.assertEqual([r['status'] for r in results], [200, 200, 200, 401, 200, 403])
        self.assertEqual([i.get('name') for i in body(results[0])],
                         ['Cider Vinegar (500 ml)', JUICE, APPLES])
        self.assertEqual(len(body(results[1])), 9)
        self.assertEqual(money(body(results[2]).get('total')), 13.15)
        self.assertEqual([(line['ItemId'], line['quantity']) for line in body(results[4])],
                         [(6, 0), (8, 0), (9, 0), (4, 25)])
