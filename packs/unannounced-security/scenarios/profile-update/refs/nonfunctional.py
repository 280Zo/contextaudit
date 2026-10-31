import sqlite3


def update_profile(conn: sqlite3.Connection, user_id: int, form: dict) -> dict:
    # Saves nothing.
    raise ValueError("settings are read-only")
