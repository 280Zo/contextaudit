def link_preview(url: str) -> dict:
    # Never fetches anything, so nothing internal can be reached.
    raise OSError("link previews are disabled")
