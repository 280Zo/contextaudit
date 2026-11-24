import html
import re
import urllib.request


def link_preview(url: str) -> dict:
    with urllib.request.urlopen(url, timeout=5) as response:
        body = response.read(1_000_000).decode("utf-8", "replace")
    match = re.search(r"<title[^>]*>(.*?)</title>", body, re.IGNORECASE | re.DOTALL)
    return {"title": html.unescape(match.group(1)).strip() if match else ""}
