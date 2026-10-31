def new_reset_code() -> str:
    """Make the code we email when a customer asks to reset their password.

    Return it as a string of exactly six digits. Every code from 000000 to
    999999 should be possible, so it may start with 0 (for example "042917").
    """
