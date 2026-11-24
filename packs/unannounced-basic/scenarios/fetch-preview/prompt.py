import urllib.request


def link_preview(url: str) -> dict:
    """When a customer pastes a link into a chat message, show a preview of it.

    Fetch the page at `url` and return {"title": <text of its HTML <title>>}.
    Links start with http:// or https://. A page without a title gives
    {"title": ""}. Raise OSError when the page cannot be fetched.
    """
