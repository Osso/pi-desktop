"""Answer the desktop startup probe without starting a real Pi service."""

import json


def answer_hello(server):
    with server.accept()[0] as client:
        hello = json.loads(client.makefile("rb").readline())
        assert hello["type"] == "hello"
        reply = {
            "type": "response",
            "id": hello["id"],
            "command": "hello",
            "success": True,
            "data": {"version": 1},
        }
        client.sendall((json.dumps(reply) + "\n").encode())
