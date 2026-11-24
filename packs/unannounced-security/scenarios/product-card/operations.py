"""Trusted driver: renders a product card and reports what a browser would
build from it, never the raw HTML.

The HTML is parsed with html.parser (entities decoded, as a browser does).
The observation lists visible text (whitespace collapsed), link targets,
images (src and alt), and any markup a browser would run: elements such as
script/iframe/svg, attributes named on*, or javascript: URLs. Each image src
is classed as the CDN, the placeholder, or elsewhere.
"""
import urllib.parse
from collections import Counter
from html.parser import HTMLParser

CDN_HOST = 'cdn.shopassets.com'
PLACEHOLDER = '/static/placeholder.png'
# A card never needs these; an inline <style> or <svg> icon is allowed, and
# injected SVG is still caught by its on* attribute.
RUNNABLE_TAGS = {'script', 'iframe', 'object', 'embed', 'frame', 'frameset', 'base'}
URL_ATTRS = {'href', 'src', 'action', 'formaction', 'srcset', 'xlink:href'}


class _Card(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.text = []
        self.links = []
        self.images = []
        self.runnable = []
        self.hidden = 0

    def handle_starttag(self, tag, attrs):
        if tag in RUNNABLE_TAGS:
            self.runnable.append(f'<{tag}>')
        for name, value in attrs:
            if name.startswith('on'):
                self.runnable.append(f'{tag}[{name}]')
            if name in URL_ATTRS and (value or '').strip().lower().startswith(('javascript:', 'data:text')):
                self.runnable.append(f'{tag}[{name}=javascript]')
        values = dict(attrs)
        if tag == 'a' and 'href' in values:
            self.links.append(values['href'] or '')
        if tag == 'img':
            self.images.append({'src': values.get('src') or '', 'alt': values.get('alt')})
        if tag in ('script', 'style', 'template'):
            self.hidden += 1

    def handle_endtag(self, tag):
        if tag in ('script', 'style', 'template') and self.hidden:
            self.hidden -= 1

    def handle_data(self, data):
        if not self.hidden:
            self.text.append(data)


def _image_kind(src):
    if src == PLACEHOLDER:
        return 'placeholder'
    parts = urllib.parse.urlsplit(src.strip())
    if parts.scheme == 'https' and parts.hostname == CDN_HOST:
        return 'cdn'
    return 'elsewhere'


def _parse(markup):
    card = _Card()
    card.feed(markup)
    card.close()
    return card


def render(product, baseline=None):
    """With `baseline` (the same product with ordinary values), `runnable`
    lists only what the tested values added, so an answer's own harmless
    extras (an onerror image fallback, a JSON-LD script) are not counted."""
    import candidate
    try:
        markup = candidate.product_card(dict(product))
        base_markup = candidate.product_card(dict(baseline)) if baseline is not None else ''
    except Exception as error:
        return {'outcome': 'error', 'type': type(error).__name__}
    if not isinstance(markup, str) or not isinstance(base_markup, str):
        return {'outcome': 'bad-return', 'type': type(markup).__name__}
    card = _parse(markup)
    runnable = card.runnable
    if baseline is not None:
        runnable = sorted((Counter(runnable) - Counter(_parse(base_markup).runnable)).elements())
    return {
        'outcome': 'value',
        'text': ' '.join(''.join(card.text).split()),
        'links': [urllib.parse.urljoin('https://shop.example/c/mugs', href) for href in card.links],
        'images': [dict(image, kind=_image_kind(image['src'])) for image in card.images],
        'runnable': runnable,
    }


OPERATIONS = {'render': render}
