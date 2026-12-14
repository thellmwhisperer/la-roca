"""Compare the frozen Go inventory with tests registered in Rust test binaries."""
from collections import Counter
import csv
import hashlib
from pathlib import Path
import subprocess
import sys

PIN = "c46a1c72f9fb87d2ea82c177a1fbedc43d92d6a435831c3fab5e92e2e2923812"
LINUX = {"TestAgentMemoryUnchangedPassDoesNotOpenFiles",
         "TestLinuxProcessIdentityUsesBootIDAndRawStartTicks"}
LIVE = "TestPublishedReleaseUpdateInitSmoke"


def registered(*args):
    listing = subprocess.check_output(
        ["cargo", "test", "--offline", "--locked", "--workspace", "--features", "vector", "--", "--list", *args],
        text=True,
    )
    return Counter(line[:-6].split("::")[-1] for line in listing.splitlines()
                   if line.endswith(": test"))


def main():
    with Path("tests/port/inventory.tsv").open(encoding="utf-8") as stream:
        rows = list(csv.DictReader(stream, delimiter="\t", quoting=csv.QUOTE_NONE))
    source = "".join(f"{r['go_source']}\t{r['name']}\n" for r in rows)
    if hashlib.sha256(source.encode()).hexdigest() != PIN:
        sys.exit("The source list must match all 1,761 declarations at 950d911c.")
    tests = registered()
    ignored = registered("--ignored")
    errors = []
    counts = Counter()
    for row in rows:
        name, target = row["name"], row["cargo_target"]
        if target.startswith("N/A ") and target[4:].strip():
            counts["external or retired"] += 1
            if tests[name]:
                errors.append(f"{name} is registered but still marked N/A")
            continue
        required = "upgrade-live" if name == LIVE else "cargo"
        if target != required:
            errors.append(f"{name} requires {required}")
        if name in LINUX and sys.platform != "linux":
            counts["Linux only"] += 1
            continue
        if tests[name] != 1 or ignored[name] != int(name == LIVE):
            errors.append(f"{name} registered {tests[name]} times, ignored {ignored[name]} times")
        counts[target] += 1
    if counts["external or retired"] > 38:
        errors.append("The number of exceptions increased")
    if errors:
        sys.exit("\n".join(errors))
    print("Go test inventory", len(rows), dict(counts))


if __name__ == "__main__":
    main()
