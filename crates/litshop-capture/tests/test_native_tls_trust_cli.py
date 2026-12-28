#!/usr/bin/env python3
"""Opt-in isolated Linux native CLI TLS test (OpenSSL/Python fixture).

Only temporary private test keys and an explicitly configured trust bundle for
child processes. Never changes the OS trust store, never disables verification,
never makes an external request. Use Windows certificate store testing separately.
"""
import argparse
import hashlib
import http.server
import json
import os
import pathlib
import ssl
import subprocess
import tempfile
import threading

FEED = b"""<?xml version="1.0"?><rss version="2.0"><channel><title>TLS fixture</title><link>https://localhost/</link><description>Independent local fixture</description><item><title>Verified local feed entry</title><guid isPermaLink="false">tls-fixture-1</guid></item></channel></rss>"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable")
    args = parser.parse_args()
    exe = pathlib.Path(args.executable).resolve(strict=True)
    sha = hashlib.sha256(exe.read_bytes()).hexdigest()
    with tempfile.TemporaryDirectory(prefix="lit-metadata-tls-") as folder:
        root = pathlib.Path(folder)
        empty = root / "empty-ca-dir"
        empty.mkdir()

        def openssl(*command):
            result = subprocess.run(["openssl", *command], cwd=root,
                                    capture_output=True, timeout=30)
            assert result.returncode == 0, "temporary fixture certificate generation failed"

        for name in ("trusted", "unrelated"):
            openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-sha256",
                    "-days", "2", "-subj", f"/CN=Lit local test CA {name}",
                    "-addext", "basicConstraints=critical,CA:TRUE",
                    "-addext", "keyUsage=critical,keyCertSign,cRLSign",
                    "-keyout", f"{name}.key", "-out", f"{name}.pem")
        openssl("req", "-newkey", "rsa:2048", "-nodes", "-sha256",
                "-subj", "/CN=localhost", "-keyout", "server.key", "-out", "server.csr")
        (root / "server.ext").write_text("basicConstraints=critical,CA:FALSE\n"
                                         "keyUsage=critical,digitalSignature,keyEncipherment\n"
                                         "extendedKeyUsage=serverAuth\nsubjectAltName=DNS:localhost\n")
        openssl("x509", "-req", "-in", "server.csr", "-CA", "trusted.pem", "-CAkey",
                "trusted.key", "-CAcreateserial", "-sha256", "-days", "2", "-extfile",
                "server.ext", "-out", "server.pem")
        received = []

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                received.append(self.path)
                self.send_response(200)
                self.send_header("Content-Type", "application/rss+xml")
                self.send_header("Content-Length", str(len(FEED)))
                self.end_headers()
                self.wfile.write(FEED)

            def log_message(self, *args):
                pass

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(root / "server.pem", root / "server.key")
        server.socket = context.wrap_socket(server.socket, server_side=True)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            port = server.server_port

            def preview(address, trust):
                env = os.environ.copy()
                # Explicit fixture trust for this child process only. Respect
                # hostname validation and never issue requests outside loopback.
                env.update(SSL_CERT_FILE=str(root / f"{trust}.pem"),
                           SSL_CERT_DIR=str(empty),
                           NO_PROXY="localhost,127.0.0.1", no_proxy="localhost,127.0.0.1")
                return subprocess.run([str(exe), "--library", str(root / "library"),
                                       "feed-preview", f"https://{address}:{port}/feed"],
                                      env=env, text=True, capture_output=True, timeout=30)

            good = preview("localhost", "trusted")
            assert good.returncode == 0, good.stderr
            entries = json.loads(good.stdout)
            assert [e["title"] for e in entries] == ["Verified local feed entry"]
            assert received == ["/feed"], received
            untrusted = preview("localhost", "unrelated")
            assert untrusted.returncode != 0, "untrusted certificate accepted"
            assert any(word in untrusted.stderr.lower() for word in
                       ("unknownissuer", "certificate", "tls")), untrusted.stderr
            assert received == ["/feed"], "HTTP data arrived despite untrusted CA"
            wrong_name = preview("127.0.0.1", "trusted")
            assert wrong_name.returncode != 0, "trusted certificate with wrong hostname accepted"
            assert any(word in wrong_name.stderr.lower() for word in
                       ("notvalidforname", "certificate", "tls")), wrong_name.stderr
            assert received == ["/feed"], "HTTP data arrived despite wrong hostname"
            assert hashlib.sha256(exe.read_bytes()).hexdigest() == sha
            print(json.dumps({"cli_sha256": sha, "actual_local_tls": True,
                              "process_scoped_native_ca_bundle_accepted": True,
                              "untrusted_ca_rejected": True, "wrong_hostname_rejected": True,
                              "fixture_http_requests": len(received),
                              "global_trust_store_changed": False,
                              "certificate_verification_disabled": False}, indent=2))
        finally:
            server.shutdown()
            server.server_close()
            thread.join(timeout=5)


if __name__ == "__main__":
    main()
