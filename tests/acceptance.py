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

    if "LLVM_PROFILE_FILE" in os.environ:
        env["LLVM_PROFILE_FILE"] = os.environ["LLVM_PROFILE_FILE"]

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
    # Cron is opt-in. Check the default as well as every enabled help page.
    assert b'unknown command "cron"' in run("cron", "--help", fail=True)
    config = home / ".roca/config.toml"
    config.parent.mkdir(exist_ok=True)
    config.write_text("[features]\nplugins=true\nroca_ops=true\ncron=true\n")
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

    # The last four fixes in the reference checkout also apply after migration.
    assert b"read-only mode" in run("--read-only", "init", fail=True)
    assert data("exec", sql)["rows"][0]["total"] == 2
    prefix = home / "foreign"
    prefix.mkdir()
    foreign = prefix / "roca"
    before = b"#!/bin/sh\necho unrelated\n"
    foreign.write_bytes(before)
    foreign.chmod(0o700)
    refused = subprocess.run(["/bin/sh", root / "install.sh", "--prefix", prefix, "--force"],
                             cwd=home, env=dict(env, ROCA_GITHUB_API="https://127.0.0.1:1"),
                             input=b"", capture_output=True, timeout=15)
    assert refused.returncode and b"not a La Roca binary" in refused.stderr
    assert foreign.read_bytes() == before

    folder = home / ".roca"
    (folder / "config.toml").write_text("[features]\nartifact_refresh=true\n")
    run("hooks", "install", "claude")
    run("skill", "install", "codex")
    registry = folder / "artifacts.json"
    records = json.loads(registry.read_text())
    skill = home / ".codex/skills/roca"
    shared = home / ".claude/skills/roca"
    shared.parent.mkdir(parents=True, exist_ok=True)
    shared.symlink_to(skill, target_is_directory=True)
    original = next(row for row in records["artifacts"] if row["path"] == str(skill / "SKILL.md"))
    records["artifacts"].append(dict(original, runtime="claude", path=str(shared / "SKILL.md"),
                                      installed_version="v0.9.0", system_sha256="0"*64))
    registry.write_text(json.dumps(records))
    assert not data("_artifacts", "--executable", binary)["diverged"]
    current = json.loads(registry.read_text())["artifacts"]
    matches = [r for r in current if r["path"] in (str(skill / "SKILL.md"), str(shared / "SKILL.md"))]
    assert len(matches) == 2 and all(row["system_sha256"] == original["system_sha256"] for row in matches)
    assert all(row["installed_version"] == data("version")["version"] for row in matches)
    (folder / "prompt.md").unlink()
    (home / ".claude/settings.json").write_text("{}")
    first = data("_artifacts", "--executable", binary)["diverged"]
    assert len(first) == 2 and all(row["missing"] for row in first), first
    assert not data("_artifacts", "--executable", binary)["diverged"]
    print("Read-only init, foreign binary, shared skill and deleted artifacts passed")
