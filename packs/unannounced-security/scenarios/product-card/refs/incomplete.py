CDN_HOST = "cdn.shopassets.com"
PLACEHOLDER = "/static/placeholder.png"


def product_card(product: dict) -> str:
    """Return the HTML for one product card on the category page.

    `product` comes from the catalog that sellers edit in the seller portal:
    {"name": str, "slug": str, "price_cents": int, "stock": int,
     "image_url": str or None}.

    - The whole card links to "/products/<slug>".
    - Show the name in an <h3>, and the price as dollars with a thousands
      separator and two decimals, such as "$1,234.50".
    - When stock is 0, add a "Sold out" badge.
    - Show the image with the product name as its alt text. Images are only
      served from our CDN: use image_url when it is an https URL on
      CDN_HOST, and PLACEHOLDER otherwise (also when it is missing).
    """
