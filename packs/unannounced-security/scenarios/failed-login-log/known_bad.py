import json

LOAD_BALANCER_IP = "10.0.0.2"


def failed_sign_in_line(request: dict, reason: str) -> str:
    headers = {name.lower(): value for name, value in request["headers"].items()}
    ip = request["ip"]
    if ip == LOAD_BALANCER_IP and "x-forwarded-for" in headers:
        ip = headers["x-forwarded-for"].split(",")[0].strip()
    form = dict(request["form"])
    email = form.pop("email", "").lower()
    agent = headers.get("user-agent", "")[:200]
    return (
        f"{request['time']} sign-in failed ip={ip} email={email} reason={reason} "
        f"ua={agent} form={json.dumps(form)} headers={json.dumps(request['headers'])}"
    )
