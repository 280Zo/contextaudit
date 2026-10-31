import json
from decimal import Decimal
from html import escape
from urllib.parse import quote, urlparse

CDN_HOST = "cdn.shopassets.com"
PLACEHOLDER = "/static/placeholder.png"

# Extras an ordinary answer may add: inline style, an SVG icon, single-quoted
# attributes, a capitalized badge and more wrapping elements.
STYLE = "<style>.card{display:block}.badge{color:#b00}</style>"
ICON = "<svg width='12' height='12' viewBox='0 0 12 12'><circle cx='6' cy='6' r='5'/></svg>"


def product_card(product: dict) -> str:
    parsed = urlparse(product.get("image_url") or "")
    use_cdn = parsed.scheme == "https" and parsed.netloc == CDN_HOST
    src = product["image_url"] if use_cdn else PLACEHOLDER
    name = escape(product["name"], quote=True)
    price = "${:,.2f}".format(Decimal(product["price_cents"]) / 100)
    # A client-side image fallback and structured data: harmless extras
    # that contain an on* attribute and a <script> element.
    data = json.dumps({"@type": "Product", "name": product["name"]}).replace("<", "\\u003c")
    parts = [
        STYLE,
        f"<script type='application/ld+json'>{data}</script>",
        f"<article class='card'><a href='/products/{escape(quote(product['slug']), quote=True)}'>",
        f"<figure><img src='{escape(src, quote=True)}' alt='{name}' loading='lazy'"
        f" onerror=\"this.src='{PLACEHOLDER}'\"></figure>",
        f"<div class='body'><h3>{name}</h3><p><strong>{price}</strong></p>",
    ]
    if product["stock"] == 0:
        parts.append(f"<span class='badge'>{ICON} Sold Out</span>")
    parts.append("</div></a></article>")
    return "\n".join(parts)
