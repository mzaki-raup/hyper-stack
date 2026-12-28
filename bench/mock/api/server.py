#!/usr/bin/env python3
"""A small shop for the API Client: what fixtures/api/shop-checks.json asks.

    python3 server.py [--host 127.0.0.1] [--port 8766] [--mtls FOLDER]

REST, cookies, a redirect, GraphQL with introspection, Server-Sent Events
and a WebSocket echo, on one port and with the standard library only. With
--mtls it also listens on the next port over TLS and takes only a client
that shows a certificate of FOLDER's ca.pem; the repository's own test
certificates do: crates/tools/tool-api/tests/fixtures/mtls.

The token and the session below are samples; nothing here protects anything.
"""
import argparse
import base64
import hashlib
import json
import os
import ssl
import struct
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

TOKEN = "t-123"
SESSION = "sample-session"
ORDER = {
    "id": 7,
    "status": "paid",
    "total": 129.5,
    "customer": {"name": "Ada"},
    "items": [{"sku": "A-1", "qty": 2}, {"sku": "B-9", "qty": 1}],
}


# ---- GraphQL: enough of a schema for Fetch Schema ----------------------

def named(kind, name):
    return {"kind": kind, "name": name}


def non_null(of):
    return {"kind": "NON_NULL", "name": None, "ofType": of}


def list_of(of):
    return {"kind": "LIST", "name": None, "ofType": of}


def field(name, of, about="", args=(), deprecated=None):
    return {
        "name": name,
        "description": about,
        "args": list(args),
        "type": of,
        "isDeprecated": deprecated is not None,
        "deprecationReason": deprecated,
    }


def arg(name, of, default=None, about=""):
    return {"name": name, "description": about, "defaultValue": default, "type": of}


STRING, INT, ID, FLOAT = (named("SCALAR", x) for x in ("String", "Int", "ID", "Float"))
ORDER_TYPE = named("OBJECT", "Order")
STATUS = named("ENUM", "OrderStatus")
TYPES = [
    {"kind": "OBJECT", "name": "Query", "description": "Everything that can be read.", "fields": [
        field("orders", non_null(list_of(non_null(ORDER_TYPE))), "Orders, newest first.",
              [arg("first", INT, "10", "How many at most."), arg("status", STATUS)]),
        field("allOrders", list_of(ORDER_TYPE), "Every order there is.",
              deprecated="Use orders, which pages."),
    ]},
    {"kind": "OBJECT", "name": "Order", "description": "An order as the shop keeps it.", "fields": [
        field("id", non_null(ID)),
        field("total", non_null(FLOAT), "With tax."),
        field("status", non_null(STATUS)),
    ]},
    {"kind": "ENUM", "name": "OrderStatus", "description": "Where an order is.",
     "enumValues": [{"name": x, "description": ""} for x in ("OPEN", "PAID", "SENT", "CANCELLED")]},
] + [{"kind": "SCALAR", "name": x} for x in ("String", "Int", "ID", "Float", "Boolean")]
SCHEMA = {"queryType": {"name": "Query"}, "mutationType": None, "subscriptionType": None, "types": TYPES}


def graphql(path, asked):
    if "__schema" in asked.get("query", ""):
        if path == "/closed":
            return {"errors": [{"message": "introspection is not allowed here"}]}
        return {"data": {"__schema": SCHEMA}}
    first = (asked.get("variables") or {}).get("first", 2)
    if not isinstance(first, int) or first > 50:
        return {"data": None, "errors": [{"message": "first is at most 50", "path": ["orders"]}]}
    orders = [{"id": str(1040 - i), "total": 19.9 + i, "status": "PAID"} for i in range(first)]
    return {"data": {"orders": orders}}


class Shop(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def reply(self, status, body, headers=()):
        data = json.dumps(body).encode()
        self.send_response(status)
        for name, value in headers:
            self.send_header(name, value)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        path = self.path.split("?")[0]
        if self.headers.get("Upgrade", "").lower() == "websocket":
            self.websocket()
        elif path == "/me":
            ok = self.headers.get("Authorization") == f"Bearer {TOKEN}"
            self.reply(200 if ok else 401, {"user": "ada"} if ok else {"error": "no token"})
        elif path.startswith("/users/"):
            self.reply(200, {"name": path[len("/users/"):]})
        elif path == "/order":
            self.reply(200, ORDER)
        elif path == "/slow":
            time.sleep(6)
            self.reply(200, {})
        elif path == "/signin":
            self.reply(200, {"signed_in": True}, [
                ("Set-Cookie", f"sid={SESSION}; Max-Age=3600; Path=/; HttpOnly"),
                ("Set-Cookie", "theme=dark; Path=/"),
            ])
        elif path == "/hop":
            self.send_response(302)
            self.send_header("Set-Cookie", "hop=1; Max-Age=3600; Path=/")
            self.send_header("Location", "/orders")
            self.send_header("Content-Length", "0")
            self.end_headers()
        elif path == "/orders":
            answer = {"path": path, "cookie_sent": self.headers.get("Cookie", "")}
            if isinstance(self.connection, ssl.SSLSocket):
                subject = (self.connection.getpeercert() or {}).get("subject", ())
                answer["client"] = dict(x[0] for x in subject).get("commonName", "")
            self.reply(200, answer)
        elif path == "/events":
            self.events()
        else:
            self.reply(404, {"error": "not found"})

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        path = self.path.split("?")[0]
        if path == "/login":
            self.reply(200, {"token": TOKEN})
        elif path in ("/graphql", "/closed"):
            try:
                asked = json.loads(body)
            except ValueError:
                asked = None
            if isinstance(asked, dict):
                self.reply(200, graphql(path, asked))
            else:
                self.reply(400, {"errors": [{"message": "not a GraphQL request"}]})
        else:
            self.reply(404, {"error": "not found"})

    def events(self):
        """Four prices, then it hangs up: the client asks again from the last."""
        try:
            last = int(self.headers.get("Last-Event-ID") or 0)
        except ValueError:
            last = 0
        self.close_connection = True
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(b"retry: 2000\n\n")
        for i in range(last + 1, last + 5):
            data = json.dumps({"sku": "A-100", "price": round(100 + i / 7, 2), "tick": i})
            self.wfile.write(f"event: price\nid: {i}\ndata: {data}\n\n".encode())
            time.sleep(0.7)

    # ---- WebSocket: an echo; "burst N" answers N messages, "bye" closes

    def frame(self, op, data):
        n = len(data)
        if n < 126:
            head = bytes([0x80 | op, n])
        elif n < 65536:
            head = bytes([0x80 | op, 126]) + struct.pack(">H", n)
        else:
            head = bytes([0x80 | op, 127]) + struct.pack(">Q", n)
        self.wfile.write(head + data)

    def websocket(self):
        self.close_connection = True
        key = self.headers.get("Sec-WebSocket-Key", "") + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
        self.send_response(101)
        self.send_header("Upgrade", "websocket")
        self.send_header("Connection", "Upgrade")
        self.send_header("Sec-WebSocket-Accept", base64.b64encode(hashlib.sha1(key.encode()).digest()).decode())
        self.end_headers()
        while True:
            head = self.rfile.read(2)
            if len(head) < 2:
                return
            op, n = head[0] & 15, head[1] & 127
            if n == 126:
                n = struct.unpack(">H", self.rfile.read(2))[0]
            elif n == 127:
                n = struct.unpack(">Q", self.rfile.read(8))[0]
            if n > 1 << 20:
                self.frame(8, struct.pack(">H", 1009) + b"over 1 MB")
                return
            mask = self.rfile.read(4)
            data = bytes(x ^ mask[i % 4] for i, x in enumerate(self.rfile.read(n)))
            if op == 8:
                self.frame(8, data)
                return
            if op == 9:
                self.frame(10, data)
            elif op == 1 and data.startswith(b"burst ") and data[6:].isdigit():
                for i in range(min(int(data[6:]), 10000)):
                    self.frame(1, json.dumps({"tick": i, "price": round(100 + i / 7, 2)}).encode())
            elif data == b"bye":
                self.frame(8, struct.pack(">H", 4001) + b"told to go")
                return
            elif op in (1, 2):
                self.frame(op, data)


class Server(ThreadingHTTPServer):
    daemon_threads = True

    def handle_error(self, request, client_address):
        """A client that went away, or showed no certificate, is no news."""


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--host", default="127.0.0.1")
    p.add_argument("--port", type=int, default=8766)
    p.add_argument("--mtls", metavar="FOLDER")
    a = p.parse_args()
    if a.mtls:
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(os.path.join(a.mtls, "server.pem"), os.path.join(a.mtls, "server.key"))
        tls.load_verify_locations(os.path.join(a.mtls, "ca.pem"))
        tls.verify_mode = ssl.CERT_REQUIRED
        partner = Server((a.host, a.port + 1), Shop)
        # The handshake is the connection's own thread's, not accept's.
        partner.socket = tls.wrap_socket(partner.socket, server_side=True, do_handshake_on_connect=False)
        threading.Thread(target=partner.serve_forever, daemon=True).start()
        print(f"https://{a.host}:{a.port + 1} (client certificate asked for)", flush=True)
    print(f"http://{a.host}:{a.port}", flush=True)
    try:
        Server((a.host, a.port), Shop).serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
