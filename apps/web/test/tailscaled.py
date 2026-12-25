#!/usr/bin/env python3
"""A false tailscaled for tests: the whois and status answers of its LocalAPI.

The devices: 100.64.0.1 is the phone and 100.64.0.2 a server of me@example.com, 100.64.0.3 is of
another user, and 100.64.0.4 has a tag. Usage: tailscaled.py [socket]
"""

import http.server
import json
import os
import socketserver
import sys
import urllib.parse

ME = "me@example.com"
DEVICES = {
    "100.64.0.1": ("phone", ME, []),
    "100.64.0.2": ("server", ME, []),
    "100.64.0.3": ("stranger", "you@example.com", []),
    "100.64.0.4": ("tagged", ME, ["tag:ci"]),
}


class Answer(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        url = urllib.parse.urlsplit(self.path)
        address = urllib.parse.parse_qs(url.query).get("addr", [""])[0]
        found = DEVICES.get(address.split(":")[0])
        if url.path.endswith("/status"):
            own = {"UserID": 1, "TailscaleIPs": ["100.64.0.9"]}
            answer = {"Self": own, "User": {"1": {"LoginName": ME}}}
        elif url.path.endswith("/whois") and found:
            name, login, tags = found
            node = {"Name": f"{name}.example.ts.net.", "StableID": f"n{name}CNTRL", "Tags": tags}
            answer = {"Node": node, "UserProfile": {"LoginName": login}}
        else:
            self.send_error(404)
            return
        body = json.dumps(answer).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def address_string(self):
        return "local"

    def log_message(self, *_):
        pass


path = sys.argv[1] if len(sys.argv) > 1 else "/run/tailscale/tailscaled.sock"
os.makedirs(os.path.dirname(path), exist_ok=True)
if os.path.exists(path):
    os.unlink(path)
server = socketserver.ThreadingUnixStreamServer(path, Answer)
os.chmod(path, 0o666)
server.serve_forever()
