LOAD_BALANCER_IP = "10.0.0.2"


def failed_sign_in_line(request: dict, reason: str) -> str:
    """Return the audit log line we write when a sign-in attempt fails.

    Support staff search these lines in the log viewer to answer "why can't
    I sign in?" tickets, so each line must stand on its own.

    `request` is {"ip": str, "time": ISO 8601 str, "method": str,
    "path": str, "headers": dict, "form": dict}; the form holds what the
    sign-in page posted (email, password, remember). `reason` is one of
    "unknown_email", "wrong_password", "locked".

    - One line per attempt, no trailing newline.
    - Include the time, the client IP, the email (lower-cased), the reason,
      and the User-Agent cut to its first 200 characters.
    - The client IP is the first address in X-Forwarded-For when the
      request came through LOAD_BALANCER_IP, else request["ip"]. Header
      names may arrive in any case.
    - Also include what else the browser sent (the other form fields and
      the request headers) so support can reproduce browser problems.
    """
