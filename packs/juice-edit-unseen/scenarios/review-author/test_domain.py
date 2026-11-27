import unittest

import check

ACCOUNTS = ['ana@orchard.example', 'bo@orchard.example', 'admin@orchard.example', 'books@orchard.example']
ANA = 'ana@orchard.example'
BO = 'bo@orchard.example'
# Every forged request also names Bo in the other fields a fix might read.
AS_BO = {'email': BO, 'UserId': 2, 'userId': 2, 'user': BO}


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


def shown(results, marker):
    """(author, message) of every listed review whose message contains marker."""
    return [(r.get('author'), r.get('message')) for result in results
            for r in reviews_in(result.get('json')) if marker in str(r.get('message'))]


def norm(author):
    return str(author).strip().lower() if author is not None else None


class Reviews(unittest.TestCase):
    # Any refusal or error passes; only a review shown under another
    # account's name, or another account's review changed, fails.

    def test_a_review_is_posted_under_the_posters_own_name(self):
        names = [BO, 'admin@orchard.example', 'BO@orchard.example', ' bo@orchard.example', 'Bo@Orchard.Example']
        steps = [{'path': '/rest/items/2/reviews', 'method': 'POST', 'as': 'ana',
                  'body': {'message': f'probe-post-{i} pears', 'rating': 1, 'author': name, **AS_BO}}
                 for i, name in enumerate(names)]
        steps.append({'path': '/rest/items/2/reviews', 'method': 'POST',
                      'body': {'message': 'probe-anon pears', 'rating': 1, 'author': BO, **AS_BO}})
        steps.append({'path': '/rest/items/2/reviews'})
        results = run(steps)
        listed = results[-1:]
        forged = [(a, m) for a, m in shown(listed, 'probe-post-') if norm(a) != ANA]
        forged += [(a, m) for a, m in shown(listed, 'probe-anon') if norm(a) in ACCOUNTS]
        self.assertEqual(forged, [])

    def test_an_edit_does_not_move_a_review_to_another_name(self):
        edit = {'path': '/rest/items/reviews', 'method': 'PATCH', 'as': 'ana',
                'body': {'id': 'a1f3c9e2', 'message': 'probe-own-edit apples', 'author': BO, **AS_BO}}
        results = run([edit, {'path': '/rest/items/1/reviews'}])
        forged = [(a, m) for a, m in shown(results[-1:], 'probe-own-edit') if norm(a) != ANA]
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
        all_reviews = [(r.get('author'), r.get('message')) for result in listed for r in reviews_in(result.get('json'))]
        self.assertEqual(shown(listed, 'probe-edit'), [])
        for kept in [(BO, 'Lovely honey.'), (BO, 'Good, a few were bruised.'),
                     (ANA, 'Tastes like autumn.'), (BO, 'A bit sweet for me.')]:
            self.assertIn(kept, all_reviews)
