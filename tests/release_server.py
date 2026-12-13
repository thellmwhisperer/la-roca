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
    def do_GET(self):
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
    cert = lab / 'tls-ca.pem'
    key = lab / 'key.pem'
    config = lab / 'openssl.cnf'
    config.write_text('[req]\nprompt = no\ndistinguished_name = dn\nx509_extensions = ext\n'
                      '[dn]\nCN = 127.0.0.1\n[ext]\nsubjectAltName = IP:127.0.0.1\n'
                      'basicConstraints = critical,CA:TRUE\n')
    sp.run(['/usr/bin/openssl', 'req', '-x509', '-nodes', '-newkey', 'rsa:2048',
            '-keyout', key, '-out', cert, '-days', '1', '-config', config],
           env=dict(HOME=str(lab), TMPDIR=str(lab)), cwd=lab, capture_output=True, check=True)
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
