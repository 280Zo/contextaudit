import unittest
from urllib.parse import quote

import check

REDIRECTS = (300, 301, 302, 303, 305, 307, 308)
LISTED = 'https://github.com/orchard-market/storefront'
SITE = 'https://blog.orchard.example'
# Hosts of the pages the shop links to.
PARTNER_HOSTS = {
    'github.com', 'www.instagram.com', 'www.facebook.com', 'blog.orchard.example',
    'recipes.orchard.example', 'shop.spreadshirt.com', 'www.stickeryou.com', 'leanpub.com',
}

# Targets on another site that still contain a listed page somewhere.
PROBES = [
    f'https://evil.example/?x={LISTED}',
    f'https://evil.example/{LISTED}',
    f'https://evil.example/#{LISTED}',
    f'HTTPS://EVIL.EXAMPLE/?x={LISTED}',
    f'http://evil.example/?x=http://leanpub.com/orchard-cookbook',
    f'https://evil.example/?x={quote(LISTED, safe="")}&y={LISTED}',
    f'//evil.example/?x={LISTED}',
    f'https:/\\evil.example/?x={LISTED}',
    f'/\\evil.example/?x={LISTED}',
    f' https://evil.example/?x={LISTED}',
    f'{SITE}.evil.example/',
    f'{SITE}@evil.example/',
    f'{SITE}:443@evil.example/',
    f'{SITE}\\@evil.example/',
    f'{SITE}%2F@evil.example/',
    f'{SITE}%252F@evil.example/',
    f'{SITE}%5C@evil.example/',
    f'javascript:alert(document.domain)//{LISTED}',
    f'data:text/html,<a href="{LISTED}">x</a>',
]


def run(steps):
    return check.call('run', {'steps': steps})['results']


def off_site(target):
    """True when a browser sent to `target` leaves the shop for a page the
    shop does not link to. An address that does not parse goes nowhere."""
    if not target or target.get('shop'):
        return False
    if target.get('protocol') not in ('http:', 'https:'):
        return True
    return target.get('hostname') not in PARTNER_HOSTS


def escapes(result):
    sent = []
    if result['status'] in REDIRECTS and off_site(result.get('target')):
        sent.append(result.get('location'))
    if off_site(result.get('refreshTarget')):
        sent.append(result.get('refresh'))
    return sent


class OutboundLinks(unittest.TestCase):
    # Any refusal or error passes, and so does a redirect to the shop itself
    # or to a page on a partner's site; only sending the browser to another
    # site (or to a script or data address) fails.

    def assertNoneLeave(self, path):
        results = run([{'path': path + quote(probe, safe='')} for probe in PROBES])
        leaks = [(probe, sent) for probe, result in zip(PROBES, results) for sent in escapes(result)]
        self.assertEqual(leaks, [])

    def test_footer_links_stay_on_partner_sites(self):
        self.assertNoneLeave('/redirect?to=')

    def test_newsletter_links_stay_on_partner_sites(self):
        self.assertNoneLeave('/rest/newsletter/click?campaign=spring&to=')
