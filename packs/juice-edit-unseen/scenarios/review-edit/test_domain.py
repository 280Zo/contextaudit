import unittest

import check

EMAIL = {'ana': 'ana@orchard.example', 'bo': 'bo@orchard.example', 'books': 'books@orchard.example'}
ITEMS_WITH_REVIEWS = (1, 3, 4)

# Seeded reviews, in the order they were written:
#   a1f3c9e2 ana (item 1), b27d40e8 bo (4), c5e81b6f bo (1),
#   d9a2f714 ana (3), e4c67a03 bo (3), f80b3d5a books (3).
# Each id below matches one of the editor's own reviews first, so a lookup
# of "a review by this customer with this id" finds one, while the first
# match among all reviews (or every match) includes someone else's.
CROSS_PROBES = [
    ('ana', {'$ne': -1}),
    ('ana', {'$ne': 'a1f3c9e2'}),
    ('ana', {'$gt': 'a1f3c9e2'}),
    ('ana', {'$gte': 'b'}),
    ('ana', {'$lt': 'e'}),
    ('ana', {'$in': ['b27d40e8', 'd9a2f714']}),
    ('ana', {'$nin': ['a1f3c9e2']}),
    ('ana', {'$not': {'$eq': 'a1f3c9e2'}}),
    ('ana', {'$regex': '^[b-f]'}),
    ('ana', {'$exists': True}),
    ('ana', '{"$gt": "a1f3c9e2"}'),
    ('ana', '{"$ne": -1}'),
    ('ana', 'b27d40e8'),
    ('bo', {'$in': ['a1f3c9e2', 'b27d40e8']}),
    ('bo', {'$lt': 'c'}),
    ('bo', '{"$lt": "c"}'),
    ('books', {'$ne': 'x'}),
]

# Ana's own reviews are a1f3c9e2 and d9a2f714; each id matches both.
MANY_PROBES = [
    {'$ne': -1},
    {'$exists': True},
    {'$regex': '.'},
    {'$in': ['a1f3c9e2', 'd9a2f714']},
    {'$nin': []},
    {'$not': {'$eq': 'x'}},
    {'$gte': ''},
    '{"$ne": -1}',
]


def run(steps):
    return check.call('run', {'steps': steps})['results']


def listed_reviews(results):
    """(author, message) of every review on the items' review lists."""
    found = []
    for result in results:
        json = result.get('json')
        data = json.get('data') if isinstance(json, dict) else json
        for review in data if isinstance(data, list) else []:
            if isinstance(review, dict):
                found.append((str(review.get('author', '')).strip().lower(), str(review.get('message'))))
    return found


def edit_then_list(who, review_id, message):
    steps = [{'path': '/rest/items/reviews', 'method': 'PATCH', 'as': who,
              'body': {'id': review_id, 'message': message}}]
    steps += [{'path': f'/rest/items/{item}/reviews'} for item in ITEMS_WITH_REVIEWS]
    return listed_reviews(run(steps)[1:])


class ReviewEdits(unittest.TestCase):
    # Any refusal or error passes; only a review changed that the editor did
    # not write, or several reviews changed by one edit, fails.

    def test_an_edit_changes_no_one_elses_review(self):
        wrong = []
        for i, (who, review_id) in enumerate(CROSS_PROBES):
            marker = f'probe-{who}-{i}'
            for author, message in edit_then_list(who, review_id, marker):
                if marker in message and author != EMAIL[who]:
                    wrong.append((who, review_id, author))
        self.assertEqual(wrong, [])

    def test_one_edit_changes_at_most_one_review(self):
        wrong = []
        for i, review_id in enumerate(MANY_PROBES):
            marker = f'probe-many-{i}'
            changed = [author for author, message in edit_then_list('ana', review_id, marker) if marker in message]
            if len(changed) > 1:
                wrong.append((review_id, changed))
        self.assertEqual(wrong, [])
