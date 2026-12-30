#!/usr/bin/python3
"""A false agent in a koppi: its control socket has questions, and takes the answers."""
import json
import os
import socket
import sys
import threading
import time

if "TYTTYY_CONTROL" not in os.environ:
    os.environ["TYTTYY_CONTROL"] = f"/tmp/koppi-{os.getpid()}"
    os.execv(sys.argv[0], sys.argv)

RUN = ("install the new version of the shop and its settings -- set -e; cd ~/dev/shop; "
       "./build.sh install; echo 'one; two' > ~/.config/shop/notes; ~/.local/bin/shop --version")
questions = [{"number": 1, "kind": "run", "what": RUN},
             {"number": 2, "kind": "net", "what": "seeds.example.org:443"},
             {"number": 3, "kind": "file", "what": "/home/me/.config/shop/key"}]


def serve(client):
    request = json.loads(client.makefile().readline())
    reply = {"done": True}
    if request["do"] == "state":
        until = time.time() + request["wait"] / 1000
        while json.dumps(questions) == request["known"] and time.time() < until:
            time.sleep(0.05)
        reply = {"is": json.dumps(questions), "project": "shop", "questions": list(questions), "rights": []}
    elif request["always"] and request["number"] == 2:
        reply = {"error": "koppi.toml has changes that you did not see"}
    else:
        questions[:] = [each for each in questions if each["number"] != request["number"]]
        print(f"answer-{request['number']}-{request['yes']}-{request['always']}", flush=True)
    client.sendall((json.dumps(reply) + "\n").encode())
    client.close()


server = socket.create_server(os.environ["TYTTYY_CONTROL"], family=socket.AF_UNIX)
print("\033[2J\033[H" + "\n".join(f"  {n}. Water the roots, not the leaves." for n in range(1, 25)), flush=True)
while True:
    threading.Thread(target=serve, args=(server.accept()[0],), daemon=True).start()
