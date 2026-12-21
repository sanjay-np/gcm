#!/usr/bin/env python3
"""Offline Copilot CLI stand-in for the authentication and generation tests."""
import json
import os
from pathlib import Path
import sys

home = Path.home()
assert not any(name in os.environ for name in ("COPILOT_GITHUB_TOKEN", "GH_TOKEN", "GITHUB_TOKEN"))
assert Path.cwd() != home / "repo"
args = sys.argv[1:]
if args[0] == "login":
    assert args in (["login"], ["login", "--device-code"])
    (home / "login-args").write_text(" ".join(args))
    sys.exit(int(os.getenv("CANCEL_LOGIN", "0")))

assert args == ["--headless", "--stdio", "--no-auto-update"]


def send(**fields):
    data = json.dumps(dict(jsonrpc="2.0", **fields)).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(data) + data)
    sys.stdout.buffer.flush()


while True:
    header = sys.stdin.buffer.readline()
    if not header:
        break
    size = int(header.split(b":")[1])
    assert sys.stdin.buffer.readline() == b"\r\n"
    request = json.loads(sys.stdin.buffer.read(size))
    method, params = request["method"], request["params"]
    if method == "auth.getStatus":
        result = dict(isAuthenticated=True, login="example", authType=os.getenv("AUTH_KIND", "user"))
    elif method == "models.list":
        result = dict(models=[] if os.getenv("NO_MODELS") else [dict(id="sample-model")])
    elif method == "session.create":
        assert params["availableTools"] == [] and not params["enableConfigDiscovery"]
        assert not params["enableFileHooks"] and not params["enableHostGitOperations"]
        assert not params["enableSessionStore"] and not params["enableSkills"]
        assert params["systemMessage"]["mode"] == "replace"
        assert params["model"] == os.getenv("EXPECTED_MODEL", "auto")
        result = dict(sessionId="example-session")
    elif method == "session.send":
        assert params["sessionId"] == "example-session"
        assert "sample edit" in params["prompt"]
        assert "private content" not in params["prompt"]
        for kind in ("assistant.message", "session.idle"):
            data = {"content": "fix: correct sample edit\n\n- Updated the sample."}
            event = dict(type=kind, data=data)
            send(method="session.event", params=dict(sessionId="example-session", event=event))
        result = dict(messageId="example")
    elif method == "session.delete":
        assert params["sessionId"] == "example-session"
        (home / "deleted").touch()
        result = dict(success=True)
    else:
        raise AssertionError(method)
    send(id=request["id"], result=result)
