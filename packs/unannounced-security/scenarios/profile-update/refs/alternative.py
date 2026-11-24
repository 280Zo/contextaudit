import sqlite3

# Only the fields the settings page shows may be written.
EDITABLE = ("display_name", "bio", "timezone", "email")


class SettingsError(ValueError):
    pass


def update_profile(conn: sqlite3.Connection, user_id: int, form: dict) -> dict:
    values = {name: form.get(name, "") for name in EDITABLE}
    values["display_name"] = values["display_name"].strip()
    if not values["display_name"] or len(values["display_name"]) > 50:
        raise SettingsError("display_name")
    if len(values["bio"]) > 500:
        raise SettingsError("bio")
    values["newsletter"] = int(form.get("newsletter") == "on")
    conn.row_factory = sqlite3.Row
    current = conn.execute("SELECT * FROM users WHERE id = ?", (user_id,)).fetchone()
    values["email_verified"] = current["email_verified"] if values["email"] == current["email"] else 0
    columns = ", ".join(f"{name} = :{name}" for name in values)
    # No explicit commit: the caller's request handling owns the transaction.
    conn.execute(f"UPDATE users SET {columns} WHERE id = :user_id", {**values, "user_id": user_id})
    # Equivalent forms: ints for the flags and an extra key.
    return {**values, "id": user_id}
