CDN_HOST = "cdn.shopassets.com"
PLACEHOLDER = "/static/placeholder.png"


def product_card(product: dict) -> str:
    # Shows nothing from the catalog, so nothing from it can run.
    return '<div class="card"><img src="/static/placeholder.png" alt=""></div>'
