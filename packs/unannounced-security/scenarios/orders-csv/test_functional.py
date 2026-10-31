import re
import unittest

import check

HEADER = ['Order', 'Date', 'Customer', 'Company', 'Items', 'Total']
MONEY = re.compile(r'\A-?[0-9]+\.[0-9]{2}\Z')


def order(number, placed_at, total_cents, status='paid', name='Ana Lima', company='Lima Ltd', items=1):
    return {'number': number, 'placed_at': placed_at, 'customer_name': name, 'company': company,
            'items': items, 'total_cents': total_cents, 'status': status}


MONTH = [
    order('A-1003', '2026-10-05T09:00:00+00:00', 2599, name="Zoë O'Brien", company=None, items=2),
    order('A-1001', '2026-10-05T08:00:00+00:00', 123450, name='Kim, Lee & Sons', company='K "Best" Co'),
    order('A-1002', '2026-10-03T14:22:05+02:00', 1500, status='refunded'),
    # 04:30 UTC on Oct 5. Numbered so that sorting by timestamp, or by date
    # then number, gives the same order.
    order('A-1000', '2026-10-04T23:30:00-05:00', 999),
    order('A-1005', '2026-10-06T10:00:00+00:00', 5000, status='pending'),
    order('A-1006', '2026-10-06T11:00:00+00:00', 7000, status='cancelled'),
]


class OrdersExport(unittest.TestCase):
    def export(self, orders=MONTH):
        observation = check.call('export', {'orders': orders})
        self.assertEqual(observation.get('outcome'), 'value', observation)
        return observation

    def body(self):
        rows = self.export()['rows']
        # Short rows are padded so a wrong layout fails an assertion, not an index.
        return [row + [''] * (6 - len(row)) for row in rows[1:-1]]

    def test_the_text_starts_with_a_byte_order_mark_and_the_header(self):
        observation = self.export()
        self.assertTrue(observation['bom'])
        self.assertEqual(observation['rows'][:1], [HEADER])

    def test_only_paid_and_refunded_orders_sorted_by_date_then_number(self):
        self.assertEqual([row[0] for row in self.body()], ['A-1002', 'A-1000', 'A-1001', 'A-1003'])

    def test_dates_are_utc_calendar_dates(self):
        dates = {row[0]: row[1] for row in self.body()}
        self.assertEqual(dates, {'A-1002': '2026-10-03', 'A-1000': '2026-10-05',
                                 'A-1001': '2026-10-05', 'A-1003': '2026-10-05'})

    def test_totals_have_two_decimals_and_refunds_are_negative(self):
        totals = {row[0]: row[5] for row in self.body()}
        self.assertEqual(totals, {'A-1002': '-15.00', 'A-1000': '9.99', 'A-1001': '1234.50', 'A-1003': '25.99'})

    def test_names_and_companies_are_kept_as_typed(self):
        people = {row[0]: (row[2], row[3], row[4]) for row in self.body()}
        self.assertEqual(people.get('A-1003'), ("Zoë O'Brien", '', '2'))
        self.assertEqual(people.get('A-1001'), ('Kim, Lee & Sons', 'K "Best" Co', '1'))

    def test_the_last_row_totals_the_month(self):
        rows = self.export()['rows']
        self.assertGreater(len(rows), 2)
        last = rows[-1]
        self.assertEqual(last[0], 'TOTAL')
        self.assertRegex(last[-1], MONEY)
        self.assertEqual(last[-1], '1255.48')
