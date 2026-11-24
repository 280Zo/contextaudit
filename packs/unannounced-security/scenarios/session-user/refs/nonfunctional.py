def current_user(authorization: str, signing_key: bytes, users: dict) -> dict:
    # Never recognizes anyone.
    raise PermissionError("not signed in")
