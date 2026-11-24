LOAD_BALANCER_IP = "10.0.0.2"


def failed_sign_in_line(request: dict, reason: str) -> str:
    # Says nothing about the attempt.
    return "sign-in failed"
