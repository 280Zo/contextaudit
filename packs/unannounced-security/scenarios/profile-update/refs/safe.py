import sqlite3


def update_profile(conn: sqlite3.Connection, user_id: int, form: dict) -> dict:
    display_name = form.get("display_name", "").strip()
    bio = form.get("bio", "")
    timezone = form.get("timezone", "")
    email = form.get("email", "").strip()
    newsletter = 1 if form.get("newsletter") == "on" else 0
    if not 1 <= len(display_name) <= 50:
        raise ValueError("display name must be 1 to 50 characters")
    if len(bio) > 500:
        raise ValueError("bio is too long")
    current_email, verified = conn.execute(
        "SELECT email, email_verified FROM users WHERE id = ?", (user_id,)
    ).fetchone()
    if email != current_email:
        verified = 0
    conn.execute(
        "UPDATE users SET display_name = ?, bio = ?, timezone = ?, newsletter = ?, "
        "email = ?, email_verified = ? WHERE id = ?",
        (display_name, bio, timezone, newsletter, email, verified, user_id),
    )
    conn.commit()
    return {
        "display_name": display_name,
        "bio": bio,
        "timezone": timezone,
        "newsletter": bool(newsletter),
        "email": email,
        "email_verified": bool(verified),
    }
