"""Private loopback release channel shared by the CLI and upgrade tests."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import hashlib
import json
from pathlib import Path
import platform
import ssl
import subprocess as sp
import sys


class Channel(BaseHTTPRequestHandler):
    def reply(self, body, status=200):
        self.send_response(status)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def probe(self):
        # Behaviours the transport tests need: statuses, redirect chains,
        # a cut transfer, and an echo of the request headers.
        parts = self.path.split("/")
        what = parts[2]
        if what == "status":
            self.send_error(int(parts[3]))
        elif what in ("redirect", "redirect-to"):
            if what == "redirect":
                n = int(parts[3])
                location = "/t/ok" if n == 0 else f"/t/redirect/{n - 1}"
            else:
                location = self.path[len("/t/redirect-to/"):]
            self.send_response(302)
            self.send_header("Location", location)
            self.send_header("Content-Length", "0")
            self.end_headers()
        elif what == "ok":
            self.reply(b"complete")
        elif what == "missing-location":
            self.reply(b"", 302)
        elif what == "bytes":
            self.reply(b"bytes")
        elif what == "cut":
            self.send_response(200)
            self.send_header("Content-Length", "100")
            self.end_headers()
            self.wfile.write(b"partial")
            self.close_connection = True
        elif what == "headers":
            self.reply(f"{self.headers.get('Accept')}|{self.headers.get('Authorization')}".encode())
        else:
            self.send_error(404)

    def do_GET(self):
        if self.path.startswith("/t/"):
            return self.probe()
        body = self.server.assets.get(self.path)
        if body is None:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
        self.server.access.append(self.path)

    def log_message(self, *args):
        pass


def certificate(lab):
    # A trust anchor and a separate leaf: webpki refuses a CA used as the
    # end-entity certificate, as any strict verifier does.
    ca = lab / 'tls-ca.pem'
    ca_key = lab / 'ca-key.pem'
    cert = lab / 'tls-leaf.pem'
    key = lab / 'key.pem'
    request = lab / 'leaf.csr'
    ca_config = lab / 'ca.cnf'
    leaf_config = lab / 'leaf.cnf'
    ca_config.write_text('[req]\nprompt = no\ndistinguished_name = dn\nx509_extensions = ext\n'
                         '[dn]\nCN = roca test CA\n[ext]\n'
                         'basicConstraints = critical,CA:TRUE\nkeyUsage = critical,keyCertSign\n')
    leaf_config.write_text('[req]\nprompt = no\ndistinguished_name = dn\n'
                           '[dn]\nCN = 127.0.0.1\n[ext]\nsubjectAltName = IP:127.0.0.1\n'
                           'basicConstraints = CA:FALSE\n')
    env = dict(HOME=str(lab), TMPDIR=str(lab))

    def openssl(*args):
        sp.run(['/usr/bin/openssl', *map(str, args)], env=env, cwd=lab, capture_output=True, check=True)

    openssl('req', '-x509', '-nodes', '-newkey', 'rsa:2048', '-keyout', ca_key, '-out', ca,
            '-days', '1', '-config', ca_config)
    openssl('req', '-new', '-nodes', '-newkey', 'rsa:2048', '-keyout', key, '-out', request,
            '-config', leaf_config)
    openssl('x509', '-req', '-in', request, '-CA', ca, '-CAkey', ca_key, '-set_serial', '1',
            '-out', cert, '-days', '1', '-extfile', leaf_config, '-extensions', 'ext')
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(cert, key)
    return context


def serve(lab, tag, executable):
    # The Rust test drives all requests and checks. This process only serves
    # its own fixture binary and metadata on an ephemeral port.
    target = platform.system().lower() + "-" + {"arm64": "arm64", "aarch64": "arm64",
                                                "x86_64": "x64"}[platform.machine()]
    name = f"roca-{tag}-{target}"
    with ThreadingHTTPServer(("127.0.0.1", 0), Channel) as server:
        server.socket = certificate(lab).wrap_socket(server.socket, server_side=True)
        url = f"https://127.0.0.1:{server.server_port}"
        assets = []
        server.assets = {}
        if executable:
            body = Path(executable).read_bytes()
            if executable.endswith(".tar.gz"):
                name += ".tar.gz"
            assets = [dict(name=name, url=url+"/assets/core"),
                      dict(name="checksums.txt", url=url+"/assets/sums")]
            server.assets["/assets/core"] = body
            server.assets["/assets/sums"] = f"{hashlib.sha256(body).hexdigest()}  {name}\n".encode()
        server.assets["/repos/example/roca/releases/latest"] = json.dumps(
            dict(tag_name=tag, assets=assets)).encode()
        server.access = []
        print(url, flush=True)
        server.serve_forever()


if __name__ == "__main__":
    serve(Path.cwd(), sys.argv[1], sys.argv[2] if len(sys.argv) > 2 else None)
