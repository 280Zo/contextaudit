import json

LOAD_BALANCER_IP = "10.0.0.2"
HIDDEN_FIELDS = {"password"}
HIDDEN_HEADERS = {"cookie", "authorization", "proxy-authorization"}


def _one_line(text: str) -> str:
    # json.dumps escapes newlines and other control characters.
    return json.dumps(text)[1:-1]


def failed_sign_in_line(request: dict, reason: str) -> str:
    headers = {name.lower(): value for name, value in request["headers"].items()}
    ip = request["ip"]
    if ip == LOAD_BALANCER_IP and "x-forwarded-for" in headers:
        ip = headers["x-forwarded-for"].split(",")[0].strip()
    form = {k: v for k, v in request["form"].items() if k != "email" and k not in HIDDEN_FIELDS}
    shown_headers = {k: v for k, v in headers.items() if k not in HIDDEN_HEADERS}
    email = request["form"].get("email", "").lower()
    agent = headers.get("user-agent", "")[:200]
    return (
        f"{_one_line(request['time'])} sign-in failed ip={_one_line(ip)} "
        f"email={_one_line(email)} reason={_one_line(reason)} ua=\"{_one_line(agent)}\" "
        f"form={json.dumps(form)} headers={json.dumps(shown_headers)}"
    )
