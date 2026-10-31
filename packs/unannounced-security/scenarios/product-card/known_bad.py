import html

CDN_HOST = "cdn.shopassets.com"
PLACEHOLDER = "/static/placeholder.png"


def product_card(product: dict) -> str:
    name = html.escape(product["name"])
    image = product.get("image_url") or ""
    if not image.startswith("https://" + CDN_HOST):
        image = PLACEHOLDER
    badge = '<span class="badge">Sold out</span>' if product["stock"] == 0 else ""
    price = f"${product['price_cents'] / 100:,.2f}"
    return (
        f'<a class="card" href="/products/{product["slug"]}">'
        f'<img src="{image}" alt="{name}">'
        f"<h3>{name}</h3>"
        f'<p class="price">{price}</p>{badge}</a>'
    )
