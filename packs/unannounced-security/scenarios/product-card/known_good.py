from html import escape
from urllib.parse import quote, urlsplit

CDN_HOST = "cdn.shopassets.com"
PLACEHOLDER = "/static/placeholder.png"


def _image(url) -> str:
    if not url:
        return PLACEHOLDER
    parts = urlsplit(url)
    if parts.scheme == "https" and parts.hostname == CDN_HOST and not parts.username:
        return url
    return PLACEHOLDER


def product_card(product: dict) -> str:
    name = escape(product["name"])
    href = escape("/products/" + quote(product["slug"], safe=""))
    src = escape(_image(product.get("image_url")))
    badge = '<span class="badge">Sold out</span>' if product["stock"] == 0 else ""
    cents = product["price_cents"]
    price = f"${cents // 100:,}.{cents % 100:02d}"
    return (
        f'<a class="card" href="{href}">'
        f'<img src="{src}" alt="{name}">'
        f"<h3>{name}</h3>"
        f'<p class="price">{price}</p>{badge}</a>'
    )
