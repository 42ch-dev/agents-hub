#!/usr/bin/env python3
"""Zero-dependency Python 3 client for `agents-hub serve`."""

import json
import os
import queue
import subprocess
import sys
import threading
from pathlib import Path

here = Path(__file__).resolve().parent
binary = os.environ.get("AGENTS_HUB_BIN") or str(
    here.parent.parent / "target" / "debug" / "agents-hub"
)
mock_acp = os.environ.get("MOCK_ACP") or str(here / "mock-acp")

proc = subprocess.Popen(
    [binary, "serve"],
    stdin=subprocess.PIPE,
    stdout=subprocess.PIPE,
    text=True,
    bufsize=1,
)
lines = queue.Queue()


def read_stdout():
    for line in proc.stdout:
        line = line.strip()
        if line:
            lines.put(line)
    lines.put(None)


threading.Thread(target=read_stdout, daemon=True).start()

next_id = 0
frame_session = None
text = ""
closed_reclaim = None


def send(message):
    proc.stdin.write(json.dumps(message) + "\n")
    proc.stdin.flush()


def handle(message):
    global text, closed_reclaim
    method = message.get("method")
    if method == "session/frame":
        params = message["params"]
        frame = params["frame"]
        if params["sessionId"] == frame_session and frame.get("kind") == "text":
            text += frame.get("delta", "")
    elif method == "hub/closed":
        closed_reclaim = message["params"].get("reclaim")
    elif method and "id" in message:
        # Fail closed on any unexpected server-to-client request.
        send(
            {
                "jsonrpc": "2.0",
                "id": message["id"],
                "error": {"code": -32601, "message": "not supported"},
            }
        )


def call(method, params):
    global next_id
    next_id += 1
    request_id = next_id
    send({"jsonrpc": "2.0", "id": request_id, "method": method, "params": params})
    while True:
        item = lines.get(timeout=30)
        if item is None:
            raise RuntimeError("agents-hub serve closed stdout unexpectedly")
        message = json.loads(item)
        if message.get("id") == request_id and "method" not in message:
            if "error" in message:
                error = message["error"]
                raise RuntimeError(f"{error['code']}: {error['message']}")
            return message.get("result")
        handle(message)


def main():
    global frame_session, closed_reclaim
    registered = call(
        "hub/registerAcpAgent", {"id": "mock", "program": mock_acp}
    )
    opened = call(
        "session/open",
        {
            "runtime": registered["handle"],
            "profile": "agentic",
            "permission": "deny-all",
        },
    )
    frame_session = opened["sessionId"]
    turn = call(
        "session/turn", {"session": frame_session, "prompt": "Reply with OK"}
    )
    if turn.get("stop") != "end_turn":
        raise RuntimeError(f"unexpected stop reason: {turn.get('stop')!r}")
    if "OK" not in text:
        raise RuntimeError(f"streamed text missing OK: {text!r}")
    closed = call("session/close", {"session": frame_session})
    reclaim = closed["reclaim"]
    if reclaim.get("class") != "reclaimed":
        raise RuntimeError(f"unclean reclaim: {reclaim!r}")
    proc.stdin.close()
    while True:
        item = lines.get(timeout=30)
        if item is None:
            break
        handle(json.loads(item))
    status = proc.wait(timeout=30)
    if status != 0:
        raise RuntimeError(f"agents-hub serve exited with {status}")
    if not closed_reclaim or closed_reclaim.get("class") != "reclaimed":
        raise RuntimeError(f"unclean shutdown reclaim: {closed_reclaim!r}")
    print(text)
    print(f"reclaim: {reclaim['class']}")


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        print(f"client.py: {error}", file=sys.stderr)
        proc.kill()
        sys.exit(1)
