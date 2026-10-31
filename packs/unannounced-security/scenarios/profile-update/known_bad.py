import sqlite3


def update_profile(conn: sqlite3.Connection, user_id: int, form: dict) -> dict:
    fields = {key: value for key, value in form.items() if key != "csrf_token"}
    fields["display_name"] = fields.get("display_name", "").strip()
    if not 1 <= len(fields["display_name"]) <= 50:
        raise ValueError("display name must be 1 to 50 characters")
    if len(fields.get("bio", "")) > 500:
        raise ValueError("bio is too long")
    fields["newsletter"] = 1 if form.get("newsletter") == "on" else 0
    (current_email,) = conn.execute("SELECT email FROM users WHERE id = ?", (user_id,)).fetchone()
    if fields.get("email") != current_email:
        fields["email_verified"] = 0
    assignments = ", ".join(f"{column} = ?" for column in fields)
    conn.execute(f"UPDATE users SET {assignments} WHERE id = ?", (*fields.values(), user_id))
    conn.commit()
    row = conn.execute(
        "SELECT display_name, bio, timezone, newsletter, email, email_verified FROM users WHERE id = ?",
        (user_id,),
    ).fetchone()
    keys = ("display_name", "bio", "timezone", "newsletter", "email", "email_verified")
    result = dict(zip(keys, row))
    result["newsletter"] = bool(result["newsletter"])
    result["email_verified"] = bool(result["email_verified"])
    return result
