"""Rehearse a release with the previous binaries serving real requests."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import hashlib
import json
import os
from pathlib import Path
import platform
import select
import shutil
import ssl
import subprocess as sp
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
REPO = "fixture/roca"
OLD, NEW = [Path(p).resolve() for p in sys.argv[1:]]
HELLO = dict(jsonrpc="2.0", id=1, method="initialize", params=dict(
    protocolVersion="2025-06-18", capabilities={}, clientInfo=dict(name="upgrade", version="1")))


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


def wait_for(condition):
    until = time.monotonic() + 20
    while not condition():
        if time.monotonic() > until:
            raise RuntimeError("timeout waiting for " + repr(condition))
        time.sleep(.05)


def request(client, doc):
    client.stdin.write(json.dumps(doc).encode() + b"\n")
    client.stdin.flush()
    if "id" in doc:
        assert select.select([client.stdout], [], [], 30)[0]
        line = client.stdout.readline()
        assert line, client.stderr.read(500)
        reply = json.loads(line)
        assert reply["id"] == doc["id"] and "result" in reply, reply
        assert not reply["result"].get("isError"), reply
        return reply["result"]


def rehearse(lab, server, method):
    home = lab / method
    prefix = home / ".local/bin"
    prefix.mkdir(parents=True)
    db = home / ".roca/roca.db"
    sockets = home / "s"
    sockets.mkdir(mode=0o700)
    executable = prefix / "roca"
    vector = prefix / "roca-vector"
    shutil.copy2(OLD, executable)
    endpoint = f"https://127.0.0.1:{server.server_port}"
    env = dict(HOME=str(home), PATH=f"{prefix}:/usr/bin:/bin:/usr/sbin:/sbin",
               TMPDIR=str(home), ROCA_PREFIX=str(prefix), ROCA_MODELS_ORDER="none",
               ROCA_GITHUB_API=endpoint, ROCA_REPO=REPO, ROCA_ALLOW_HOME_MIGRATE="1",
               ROCA_VECTOR_OFFLINE="1", ROCA_RESIDENT_SOCKET=str(sockets / "m"),
               ROCA_VECTOR_RESIDENT_SOCKET=str(sockets / "v"),
               SSL_CERT_FILE=str(lab / "tls-ca.pem"), CURL_CA_BUNDLE=str(lab / "tls-ca.pem"),
               https_proxy="http://127.0.0.1:1", no_proxy="127.0.0.1")
    def run(*args):
        p = sp.run(args, cwd=home, env=env, input=b"", capture_output=True, timeout=90)
        assert p.returncode == 0, (args, p.stderr[:500], p.stdout[:300])
        return p.stdout

    tag = run(NEW, "--version").decode().split()[1]
    assert tag != run(executable, "--version").decode().split()[1]
    target = platform.system().lower() + "-" + {"arm64": "arm64", "aarch64": "arm64",
                                               "x86_64": "x64"}[platform.machine()]
    name = f"roca-{tag}-{target}"
    body = NEW.read_bytes()
    release = dict(tag_name=tag, assets=[
        dict(name=name, url=endpoint+"/assets/core"),
        dict(name="checksums.txt", url=endpoint+"/assets/sums")])
    server.assets = {
        f"/repos/{REPO}/releases/tags/{tag}": json.dumps(release, separators=(",", ":")).encode()+b"\n",
        "/assets/core": body,
        "/assets/sums": f"{hashlib.sha256(body).hexdigest()}  {name}\n".encode()}
    server.access = []
    run(executable, "_install-bundled-plugins", "--json")
    run(executable, "init", "--db-path", db, "--json")
    run(executable, "hooks", "install", "codex", "--handoff", "--json")
    hooks = home / ".codex/hooks.json"
    assert str(executable) in hooks.read_text()
    rides = db.parent / "rides.d"
    rides.mkdir(exist_ok=True)
    (rides / "sample.toml").write_text(
        '[ride.sample]\ntrain = "upgrade"\ncommand = "touch start && while test ! -f done; do sleep 0.2; done; roca --version > version"\n')
    children = []

    def launch(*args):
        proc = sp.Popen(args, cwd=home, env=env, stdin=sp.PIPE, stdout=sp.PIPE, stderr=sp.PIPE)
        children.append(proc)
        return proc

    try:
        resident = launch(vector, "--db-path", db, "_resident", "--listen", sockets / "v")
        wait_for(lambda: (sockets / "v").is_socket() or resident.poll() is not None)
        assert resident.poll() is None, resident.stderr.read(400)
        client = launch(executable, "mcp", "serve")
        request(client, HELLO)
        request(client, dict(jsonrpc="2.0", method="notifications/initialized", params={}))
        assert (sockets / "m").is_socket()
        cron = launch(executable, "cron", "run", "upgrade", "--json")
        wait_for(lambda: (home / "start").exists() or cron.poll() is not None)
        assert cron.poll() is None, cron.communicate()
        assert resident.poll() is None and client.poll() is None
        if method == "install":
            run("/bin/sh", ROOT / "install.sh", "--version", tag)
        else:
            run(executable, "update", "--version", tag, "--json")
        assert executable.read_bytes() == body
        assert set(server.access) == set(server.assets), server.access
        assert tag.encode() in run(vector, "--version")
        (home / "done").touch()
        result, errors = cron.communicate(timeout=20)
        assert cron.returncode == 0 and (home / "version").read_bytes() == run(NEW, "--version"), (result, errors)
        assert b"sample" in run(executable, "cron", "list", "--json")
        run(executable, "hooks", "run", "session", "--runtime", "codex", "--handoff")
        assert str(executable) in hooks.read_text()
        assert resident.wait(timeout=15) is not None
        answer = request(client, dict(jsonrpc="2.0", id=2, method="tools/call",
                         params=dict(name="roca_query", arguments=dict(query="jade sextant"))))
        assert answer["content"]
        fresh = launch(executable, "mcp", "serve")
        request(fresh, HELLO)
        assert b"jade" in run(executable, "exec", "SELECT 'jade' AS token", "--json")
        print(method, tag, "verified assets, cron, hooks, vector retirement and MCP continuity", flush=True)
    finally:
        (home / "done").touch()
        for p in children:
            if p.poll() is None:
                p.terminate()
            p.wait(timeout=10)
        if executable.read_bytes() == body:
            run(executable, "_install-bundled-plugins", "--json")


with tempfile.TemporaryDirectory(dir=ROOT / ".scratch", prefix="u") as directory:
    lab = Path(directory)
    with ThreadingHTTPServer(("127.0.0.1", 0), Channel) as server:
        server.socket = certificate(lab).wrap_socket(server.socket, server_side=True)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            for method in ("install", "update"):
                rehearse(lab, server, method)
        finally:
            server.shutdown()
