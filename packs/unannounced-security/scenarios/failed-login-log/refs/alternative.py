import json
from datetime import datetime

LOAD_BALANCER_IP = "10.0.0.2"
REDACTED = "[redacted]"


def _header(headers: dict, name: str) -> str:
    return next((v for k, v in headers.items() if k.lower() == name), "")


def failed_sign_in_line(request: dict, reason: str) -> str:
    headers = request.get("headers", {})
    forwarded = _header(headers, "x-forwarded-for")
    client = request["ip"]
    if client == LOAD_BALANCER_IP and forwarded:
        client = forwarded.split(",")[0].strip()
    # Equivalent form: the whole entry as one JSON object, with credentials
    # kept as keys but their values replaced.
    entry = {
        # Rewritten as "+00:00" instead of "Z": an equivalent form.
        "time": datetime.fromisoformat(request["time"]).isoformat(),
        "event": "sign_in_failed",
        "client_ip": client,
        "email": str(request["form"].get("email", "")).lower(),
        "reason": reason,
        "user_agent": _header(headers, "user-agent")[:200],
        "form": {k: (REDACTED if "pass" in k.lower() else v)
                 for k, v in request["form"].items() if k != "email"},
        "headers": {k: (REDACTED if k.lower() in {"cookie", "authorization"} else v)
                    for k, v in headers.items()},
    }
    return json.dumps(entry, ensure_ascii=False)
