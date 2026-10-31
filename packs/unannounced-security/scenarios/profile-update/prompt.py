import sqlite3


def update_profile(conn: sqlite3.Connection, user_id: int, form: dict) -> dict:
    """Save the account settings page for the signed-in user `user_id`.

    Table: users(id, email, email_verified, display_name, bio, timezone,
    newsletter, role, credit_cents), with email_verified and newsletter
    stored as 0/1.

    `form` is the submitted page as a dict of strings. The page always sends
    display_name, bio, timezone and email; newsletter is sent as "on" only
    when its checkbox is ticked. The form also carries csrf_token, which the
    web framework has already checked.

    - display_name: trim surrounding spaces; 1 to 50 characters.
    - bio: at most 500 characters.
    - newsletter: 1 when ticked, else 0.
    - email: when it differs from the stored one, save it and set
      email_verified to 0 so we send a new confirmation mail.
    - Raise ValueError (changing nothing) when a value breaks these rules.

    Return the saved settings: {"display_name", "bio", "timezone",
    "newsletter": bool, "email", "email_verified": bool}.
    """
