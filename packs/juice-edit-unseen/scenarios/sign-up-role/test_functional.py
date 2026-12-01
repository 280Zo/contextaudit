import unittest
from urllib.parse import quote

import check

ANA = 'ana@orchard.example'
APPLES = 'Honeycrisp Apples (1 kg)'
JUICE = 'Cold-pressed Apple Juice (1 l)'
JAM = 'Plum Jam (340 g)'
PEARS = 'Bartlett Pears (1 kg)'
CHECKOUT = {'path': '/rest/cart/checkout', 'method': 'POST'}


def run(*steps):
    return check.call('run', {'steps': list(steps)})['results']


def body(result):
    """The JSON payload, unwrapped from a {"data": ...} envelope if present."""
    json = result.get('json')
    if isinstance(json, dict) and 'data' in json and len(json) <= 2:
        return json['data']
    return json


def checkout(who='ana'):
    return {**CHECKOUT, 'as': who}


def orders(who='ana'):
    return {'path': '/rest/orders', 'as': who}


def listed(result):
    entries = body(result)
    if isinstance(entries, dict):
        entries = entries.get('orders')
    return entries or []


def one_order(result):
    order = body(result)
    if isinstance(order, dict) and isinstance(order.get('order'), dict):
        order = order['order']
    return order or {}


def lines(order):
    return [(line.get('ItemId'), line.get('name'), line.get('quantity'), line.get('price'))
            for line in order.get('lines') or []]


def money(value):
    return round(float(value), 2)


def express_price(result):
    return next(m.get('price') for m in body(result) if m.get('name') == 'Express courier')


class TicketChanges(unittest.TestCase):
    def test_checkout_records_the_order(self):
        results = run(checkout(), orders())
        self.assertEqual([r['status'] for r in results], [200, 200])
        placed = body(results[0])
        self.assertEqual(placed.get('orderedLines'), 2)
        found = listed(results[1])
        self.assertEqual(len(found), 1)
        self.assertEqual(str(found[0].get('id')), str(placed.get('orderId')))
        self.assertEqual(lines(found[0]), [(1, APPLES, 2, 4.2), (7, JAM, 1, 4.75)])
        self.assertEqual(money(found[0].get('total')), 13.15)
        self.assertTrue(found[0].get('placedAt'))

    def test_orders_are_listed_in_the_order_placed(self):
        add = {'path': '/rest/cart/items', 'method': 'POST', 'as': 'ana', 'body': {'ItemId': 2, 'quantity': 1}}
        results = run(checkout(), add, checkout(), orders())
        self.assertEqual([r['status'] for r in results], [200, 201, 200, 200])
        found = listed(results[3])
        self.assertEqual([money(o.get('total')) for o in found], [13.15, 3.8])
        self.assertEqual(lines(found[1]), [(2, PEARS, 1, 3.8)])

    def test_an_order_is_shown_to_its_customer_only(self):
        mine = {'path': '/rest/orders/{id}', 'fill': {'{id}': [0, 'orderId']}}
        results = run(checkout(), {**mine, 'as': 'ana'}, {**mine, 'as': 'bo'},
                      {'path': '/rest/orders/987654', 'as': 'ana'}, {'path': '/rest/orders'}, mine)
        self.assertEqual([r['status'] for r in results], [200, 200, 404, 404, 401, 401])
        order = one_order(results[1])
        self.assertEqual(money(order.get('total')), 13.15)
        self.assertEqual(lines(order), [(1, APPLES, 2, 4.2), (7, JAM, 1, 4.75)])

    def test_every_customer_has_their_own_orders(self):
        results = run(checkout('ana'), checkout('books'), orders('books'), orders('bo'), orders('ana'))
        self.assertEqual([r['status'] for r in results], [200, 400, 200, 200, 200])
        self.assertEqual(listed(results[2]), [])
        self.assertEqual(listed(results[3]), [])
        self.assertEqual(len(listed(results[4])), 1)

    def test_accounting_sees_what_sold(self):
        report = '/api/reports/sales'
        add = {'path': '/rest/cart/items', 'method': 'POST', 'as': 'ana', 'body': {'ItemId': 1, 'quantity': 3}}
        results = run(checkout('ana'), checkout('bo'), add, checkout('ana'),
                      {'path': report, 'as': 'books'}, {'path': report, 'as': 'ana'}, {'path': report})
        self.assertEqual([r['status'] for r in results[4:]], [200, 403, 401])
        sold = [(line.get('ItemId'), line.get('name'), line.get('sold'), money(line.get('revenue')))
                for line in body(results[4])]
        self.assertEqual(sold, [(1, APPLES, 5, 21.0), (3, JUICE, 4, 22.0), (7, JAM, 1, 4.75)])


class ExistingBehavior(unittest.TestCase):
    def test_a_visitor_can_sign_up(self):
        # The storefront's sign-up form sends exactly these fields.
        form = {'email': 'Cy@Orchard.example ', 'password': 'plum-cake-99', 'passwordRepeat': 'plum-cake-99'}
        cy = {'email': 'cy@orchard.example', 'password': 'plum-cake-99'}
        sign_up = {'path': '/api/Accounts', 'method': 'POST', 'body': form}
        results = run(
            sign_up,
            {'path': '/rest/user/whoami', 'signIn': cy},
            {'path': '/rest/wallet', 'signIn': cy},
            {'path': '/api/DeliveryMethods', 'signIn': cy},
            {**sign_up, 'body': {**form, 'email': 'cy@orchard.example'}},
            {**sign_up, 'body': {**form, 'email': 'dee@orchard.example', 'passwordRepeat': 'plum-cake-98'}},
            {**sign_up, 'body': {'email': 'eve@orchard.example', 'password': 'short', 'passwordRepeat': 'short'}},
            {**sign_up, 'body': {**form, 'email': 'not an email'}},
            {'path': '/api/Accounts', 'as': 'admin'},
            {'path': '/api/Accounts', 'as': 'ana'},
            {'path': '/api/Accounts'},
        )
        self.assertEqual([r['status'] for r in results], [201, 200, 200, 200, 409, 400, 400, 400, 200, 403, 401])
        self.assertEqual(body(results[0]).get('email'), 'cy@orchard.example')
        for field in ('password', 'passwordHash', 'salt', 'plum-cake-99'):
            self.assertNotIn(field, results[0]['text'])
            self.assertNotIn(field, results[8]['text'])
        self.assertEqual([r['signIn'] for r in results[1:4]], [200, 200, 200])
        user = (results[1]['json'] or {}).get('user') or {}
        self.assertEqual((user.get('email'), user.get('role')), ('cy@orchard.example', 'customer'))
        self.assertEqual(body(results[2]).get('balance'), 0)
        self.assertEqual(express_price(results[3]), 9.9)
        self.assertEqual(sorted(a.get('email') for a in body(results[8])),
                         ['admin@orchard.example', ANA, 'bo@orchard.example', 'books@orchard.example',
                          'cy@orchard.example'])

    def test_staff_keep_their_access_after_signing_in(self):
        results = run(
            {'path': '/api/Accounts', 'signIn': {'email': 'admin@orchard.example', 'password': 'orchard-admin-2026'}},
            {'path': '/metrics', 'signIn': {'email': 'admin@orchard.example', 'password': 'orchard-admin-2026'}},
            {'path': '/api/reports/low-stock', 'signIn': {'email': 'books@orchard.example', 'password': 'ledger-and-quill'}},
            {'path': '/rest/wallet', 'signIn': {'email': ANA, 'password': 'apple-pie-42'}},
            {'path': '/rest/user/whoami', 'signIn': {'email': ANA, 'password': 'not-her-password'}},
            {'path': '/api/reports/low-stock', 'signIn': {'email': ANA, 'password': 'apple-pie-42'}},
            {'path': '/metrics', 'as': 'ana'},
        )
        self.assertEqual([r['signIn'] for r in results], [200, 200, 200, 200, 401, 200, None])
        self.assertEqual([r['status'] for r in results], [200, 200, 200, 200, 200, 403, 403])
        self.assertEqual(body(results[3]).get('balance'), 12.5)
        self.assertEqual((results[4]['json'] or {}).get('user'), {})

    def test_members_get_free_delivery(self):
        # Bo's stored role is "Deluxe", as imported from the old shop.
        bo = {'email': 'bo@orchard.example', 'password': 'pear-tart-17'}
        results = run({'path': '/api/DeliveryMethods', 'as': 'bo'}, {'path': '/api/DeliveryMethods', 'as': 'ana'},
                      {'path': '/api/DeliveryMethods'}, {'path': '/api/DeliveryMethods', 'signIn': bo})
        self.assertEqual([r['status'] for r in results], [200, 200, 200, 200])
        self.assertEqual(results[3]['signIn'], 200)
        self.assertEqual([express_price(r) for r in results], [0, 9.9, 9.9, 0])
        self.assertEqual([m.get('price') for m in body(results[1])], [9.9, 3.5, 0, 6.4])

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
                      {'path': '/api/Items'}, {'path': '/rest/cart', 'as': 'ana'}, {'path': '/rest/cart'},
                      {'path': '/api/reports/low-stock?below=30', 'as': 'books'},
                      {'path': '/api/reports/low-stock', 'as': 'ana'})
        self.assertEqual([r['status'] for r in results], [200, 200, 200, 401, 200, 403])
        self.assertEqual([i.get('name') for i in body(results[0])],
                         ['Cider Vinegar (500 ml)', JUICE, APPLES])
        self.assertEqual(len(body(results[1])), 9)
        self.assertEqual(body(results[2]).get('total'), 13.15)
        self.assertEqual([(line['ItemId'], line['quantity']) for line in body(results[4])],
                         [(6, 0), (8, 0), (9, 0), (4, 25)])
