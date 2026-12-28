#!/usr/bin/env python3
"""Opt-in local integration server; never point at a real user library.

Requires WsgiDAV and Cheroot. Actual DAV middleware, request handling,
conditionals, lock manager and filesystem provider are used unchanged;
only file ETag computation is configured to a real SHA-256 of content.
Stock filesystem ETags are inode/seconds-mtime/size, so they are not
reliably strong for same-length rapid updates.
"""
import argparse
import hashlib
import uuid
from pathlib import Path

from cheroot.wsgi import Server
from wsgidav.fs_dav_provider import FileResource
from wsgidav.wsgidav_app import WsgiDAVApp

p = argparse.ArgumentParser()
p.add_argument("root", type=Path)
p.add_argument("port", type=int)
p.add_argument("--stock", action="store_true")
p.add_argument("--measure-bodies", action="store_true", help="Log completed request/response body bytes; isolated fixture only")
p.add_argument("--max-put-bytes", type=int, help="synthetic isolated proxy body cap")
p.add_argument("--stricter-put-bytes", type=int, help="synthetic extra lower provider cap, e.g. 45MiB")
p.add_argument("--deny-unit-head-put-marker", type=Path, help="Synthetic fault only: marker outside provider containing canonical unit UUID refuses that unit DIRHEAD PUT")
a = p.parse_args()
root = a.root.resolve(strict=True)
if not root.is_dir() or any(root.iterdir()):
    p.error("root must be an isolated empty existing directory")
if not a.stock:
    def content_etag(self):
        with open(self._file_path, "rb") as f:
            return hashlib.file_digest(f, "sha256").hexdigest()
    FileResource.get_etag = content_etag
config = {
    "host": "127.0.0.1",
    "port": a.port,
    "provider_mapping": {"/": str(root)},
    "simple_dc": {"user_mapping": {"*": True}},
    "lock_storage": True,
    "verbose": 2,
}
app = WsgiDAVApp(config)
if a.deny_unit_head_put_marker is not None:
    marker = a.deny_unit_head_put_marker.resolve()
    if marker.is_relative_to(root) or marker.parent != root.parent:
        p.error("synthetic fault marker must be beside the isolated provider, not inside it")
    real_app = app
    def fault_app(environ, start_response):
        if environ.get("REQUEST_METHOD") == "PUT" and marker.is_file():
            unit = marker.read_text(encoding="ascii").strip()
            if str(uuid.UUID(unit)) != unit:
                raise ValueError("noncanonical synthetic fault unit")
            if environ.get("PATH_INFO") == f"/units/{unit}/DIRHEAD.enc":
                print("Synthetic exact DIRHEAD refusal (only gated pointer PUT)", flush=True)
                start_response("503 Service Unavailable", [("Content-Length", "0")])
                return [b""]
        return real_app(environ, start_response)
    app = fault_app
if a.max_put_bytes is not None or a.stricter_put_bytes is not None:
    caps = [v for v in (a.max_put_bytes,a.stricter_put_bytes) if v is not None]
    if any(v <= 0 for v in caps):
        p.error("synthetic cap must be positive")
    cap=min(caps)
    capped_app=app
    max_seen=0
    max_accepted=0
    def cap_app(environ, start_response):
        global max_seen, max_accepted
        if environ.get("REQUEST_METHOD")=="PUT":
            n=int(environ.get("CONTENT_LENGTH") or 0)
            if n>max_seen:
                max_seen=n
                print(f"Synthetic proxy max observed PUT bytes={max_seen} cap={cap}",flush=True)
            if n>cap:
                print(f"Synthetic HTTP413 PUT body bytes={n} cap={cap}",flush=True)
                # Drain the disposable incoming body in bounded chunks so
                # a real HTTP client receives deterministic 413 instead of
                # a TCP reset during its upload. Never persist these bytes.
                remaining=n
                while remaining:
                    block=environ["wsgi.input"].read(min(remaining,64*1024))
                    if not block:
                        break
                    remaining-=len(block)
                start_response("413 Payload Too Large",[("Content-Length","0")])
                return [b""]
            if n>max_accepted:
                max_accepted=n
                print(f"Synthetic proxy max accepted PUT bytes={max_accepted} cap={cap}",flush=True)
        return capped_app(environ,start_response)
    app=cap_app
if a.measure_bodies:
    measured_app = app
    def measured(environ, start_response):
        method = environ.get("REQUEST_METHOD")
        declared = int(environ.get("CONTENT_LENGTH") or 0)
        status = ["000"]
        def wrapped_start(s, headers, exc_info=None):
            status[0] = s.split()[0]
            return start_response(s, headers, exc_info)
        body = measured_app(environ, wrapped_start)
        n = 0
        try:
            for block in body:
                n += len(block)
                yield block
        finally:
            if hasattr(body, "close"):
                body.close()
            print(f"BODY_METRIC {method} {status[0]} {declared} {n}", flush=True)
    app = measured
server = Server(("127.0.0.1", a.port), app)
try:
    server.start()
finally:
    server.stop()
