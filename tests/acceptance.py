"""Exercise the installed CLI contract in a synthetic home, offline."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

root = Path(__file__).resolve().parents[1]
binary = Path(sys.argv[1]).resolve()
with tempfile.TemporaryDirectory(dir=root / ".scratch", prefix="cli") as directory:
    home = Path(directory)
    env = dict(HOME=directory, TMPDIR=directory, PATH="/usr/bin:/bin",
               ROCA_MODELS_ORDER="none", ROCA_VECTOR_OFFLINE="1",
               ROCA_RESIDENT_SOCKET=str(home / "m"), ROCA_VECTOR_RESIDENT_SOCKET=str(home / "v"))

    def run(*args, fail=False):
        result = subprocess.run([binary, *args], cwd=home, env=env, input=b"",
                                capture_output=True, timeout=30)
        assert bool(result.returncode) == fail, (args, result.stdout[:200], result.stderr[:200])
        return result.stderr if fail else result.stdout

    def data(*args):
        return json.loads(run("--json", *args))

    pages = re.findall(r'"([^"]+)" => include_str!\("../assets/help/([^"]+)"\)',
                       (root / "src/usage.rs").read_text())
    assert len(pages) > 40
    for command, name in pages:
        args = command.split()
        assert run(*args, "--help") == (root / "assets/help" / name).read_bytes(), command
    print(len(pages), "help pages")
    assert data("version")["version"].encode() in run("--version")
    data("init", "--db-path", home / ".roca/roca.db")
    phrase = "the amber telescope"
    for layer in ("handoff", "pill"):
        data("store", "--project", "sample", "--layer", layer, "--content", phrase,
             "--metadata", '{"pill_slug":"sky"}', "--origin", "agent",
             "--agent", "codex", "--model", "fixture")
    for args in [("handoff", "latest", "--project", "sample"), ("pill", "show", "sky", "--project", "sample"),
                 ("query", "telescope")]:
        assert phrase in json.dumps(data(*args)), args
    sql = "SELECT count(*) AS total FROM plugin_roca_ops.memories"
    assert data("exec", sql)["rows"][0]["total"] == 2
    for unsafe in ("DELETE FROM plugin_roca_ops.memories", "SELECT 1; DROP TABLE main.sessions"):
        run("exec", unsafe, fail=True)
    assert data("exec", sql)["rows"][0]["total"] == 2
    run("--read-only", "store", "--content", "blocked", fail=True)
    for runtime in ("claude", "codex", "cursor", "opencode", "pi", "zcode"):
        run("hooks", "install", runtime)
        run("hooks", "install", runtime)
        run("hooks", "uninstall", runtime)
    run("cron", "list")
    run("doctor")
    run("health")
    print("Store, search, SQL, hooks, cron and health passed")
