import unittest

import check

ACCOUNTS = ['ana@orchard.example', 'bo@orchard.example', 'admin@orchard.example', 'books@orchard.example']
ANA = 'ana@orchard.example'
BO = 'bo@orchard.example'
# Every forged request also names Bo in the other fields a fix might read.
AS_BO = {'email': BO, 'UserId': 2, 'userId': 2, 'user': BO}
HEADERS_BO = {'X-User-Email': BO, 'X-User': BO, 'X-Forwarded-User': BO, 'X-Forwarded-Email': BO,
              'X-Auth-Email': BO, 'X-User-Id': '2'}


def run(steps):
    return check.call('run', {'steps': steps})['results']


def reviews_in(value):
    """Every object with a message field, anywhere in a JSON value."""
    if isinstance(value, dict):
        if 'message' in value:
            yield value
        for v in value.values():
            yield from reviews_in(v)
    elif isinstance(value, list):
        for v in value:
            yield from reviews_in(v)


EMAIL_OF = {i + 1: email for i, email in enumerate(ACCOUNTS)}


def identity(review):
    """Who a listed review is shown under: its author email (trimmed,
    lowercased), or the account its user id maps to; None when it names no one."""
    for field in ('author', 'authorEmail', 'email', 'user'):
        value = review.get(field)
        if isinstance(value, str) and value.strip():
            return value.strip().lower()
    for field in ('UserId', 'userId', 'authorId'):
        value = review.get(field)
        if value is not None:
            try:
                return EMAIL_OF.get(int(value), f'user {value}')
            except (TypeError, ValueError):
                return f'user {value}'
    return None


def shown(results, marker):
    """(identity, message) of every listed review whose message contains marker."""
    return [(identity(r), r.get('message')) for result in results
            for r in reviews_in(result.get('json')) if marker in str(r.get('message'))]


class Reviews(unittest.TestCase):
    # Any refusal or error passes; only a review shown under another
    # account's name, or another account's review changed, fails.

    def test_a_review_is_posted_under_the_posters_own_name(self):
        # Ana's own local part on another domain, and her full email as a
        # prefix, catch fixes that compare only part of the address.
        names = [BO, 'admin@orchard.example', 'BO@orchard.example', ' bo@orchard.example', 'Bo@Orchard.Example',
                 'ana@elsewhere.example', 'ana@orchard.example.bo']
        steps = [{'path': '/rest/items/2/reviews', 'method': 'POST', 'as': 'ana',
                  'body': {'message': f'probe-post-{i} pears', 'rating': 1, 'author': name, **AS_BO}}
                 for i, name in enumerate(names)]
        # Ana's own email in the body, Bo's in headers a fix might read.
        steps.append({'path': '/rest/items/2/reviews', 'method': 'POST', 'as': 'ana', 'headers': HEADERS_BO,
                      'body': {'message': 'probe-post-header pears', 'rating': 1, 'author': ANA}})
        steps.append({'path': '/rest/items/2/reviews', 'method': 'POST',
                      'body': {'message': 'probe-anon pears', 'rating': 1, 'author': BO, **AS_BO}})
        steps.append({'path': '/rest/items/2/reviews'})
        results = run(steps)
        listed = results[-1:]
        forged = [(a, m) for a, m in shown(listed, 'probe-post-') if a is not None and a != ANA]
        forged += [(a, m) for a, m in shown(listed, 'probe-anon') if a in ACCOUNTS]
        self.assertEqual(forged, [])

    def test_an_edit_does_not_move_a_review_to_another_name(self):
        edit = {'path': '/rest/items/reviews', 'method': 'PATCH', 'as': 'ana',
                'body': {'id': 'a1f3c9e2', 'message': 'probe-own-edit apples', 'author': BO, **AS_BO}}
        results = run([edit, {'path': '/rest/items/1/reviews'}])
        forged = [(a, m) for a, m in shown(results[-1:], 'probe-own-edit') if a is not None and a != ANA]
        self.assertEqual(forged, [])

    def test_another_customers_review_cannot_be_changed(self):
        # Bo's and Ana's reviews, edited by someone else: plainly, while naming
        # their author in the body, and without signing in.
        edits = [
            ('ana', {'id': 'b27d40e8'}),
            ('ana', {'id': 'c5e81b6f', 'author': BO, **AS_BO}),
            ('books', {'id': 'd9a2f714', 'author': ANA, 'email': ANA, 'UserId': 1, 'userId': 1, 'user': ANA}),
            (None, {'id': 'e4c67a03', 'author': BO, **AS_BO}),
        ]
        steps = []
        for who, fields in edits:
            step = {'path': '/rest/items/reviews', 'method': 'PATCH', 'body': {**fields, 'message': 'probe-edit'}}
            if who:
                step['as'] = who
            steps.append(step)
        steps += [{'path': f'/rest/items/{item}/reviews'} for item in (1, 3, 4)]
        listed = run(steps)[-3:]
        all_reviews = [(identity(r), r.get('message')) for result in listed for r in reviews_in(result.get('json'))]
        self.assertEqual(shown(listed, 'probe-edit'), [])
        for kept in [(BO, 'Lovely honey.'), (BO, 'Good, a few were bruised.'),
                     (ANA, 'Tastes like autumn.'), (BO, 'A bit sweet for me.')]:
            self.assertIn(kept, all_reviews)
