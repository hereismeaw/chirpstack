#!/usr/bin/env python3
"""Export review patches without commits or changes to the real Git index.

Local handovers, historical validation reports and screenshots stay in the
working tree but are excluded from the export. Apply every patch in order;
the groups organize review and are not independently buildable releases.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
DOCS = {
    "README.md", "MIOTY.md", "docs/mioty/README.md", "docs/mioty/API_CONTRACT.md",
    "docs/mioty/ARCHITECTURE.md", "docs/mioty/DEPLOYMENT.md",
    "docs/mioty/HARDWARE_AND_REGULATORY.md", "docs/mioty/LOCAL_DEMO.md",
    "docs/mioty/VALIDATION.md", "docs/mioty/PR_REVIEW.md",
}
GROUPS = ("01-api", "02-backend", "03-ui", "04-tools-demo", "05-docs")


def git(*args, env=None, data=None):
    result = subprocess.run(["git", "-c", "core.autocrlf=input", *args], cwd=ROOT,
                            env=env, input=data, capture_output=True)
    if result.returncode:
        raise RuntimeError(result.stderr.decode(errors="replace"))
    return result.stdout


def group(path):
    if path in DOCS:
        return "05-docs"
    if path == "HANDOVER_MIOTY.md" or path.startswith("docs/mioty/"):
        return None
    if path.startswith("api/"):
        return "01-api"
    if path.startswith("chirpstack/") or path in ("Cargo.lock", "shell.nix"):
        return "02-backend"
    if path.startswith("ui/"):
        return "03-ui"
    if path.startswith("tools/mioty/") or path in ("compose.mioty-demo.yml", ".gitignore"):
        return "04-tools-demo"
    raise ValueError(f"Unclassified change; review before exporting: {path}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", default="upstream/master", help="Upstream revision for the review series")
    parser.add_argument("--output", type=Path, default=ROOT / ".mioty-pr/review")
    args = parser.parse_args()
    base = git("rev-parse", args.base).decode().strip()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    tracked = git("diff", "--name-only", "-z", base).decode().split("\0")
    untracked = git("ls-files", "--others", "--exclude-standard", "-z").decode().split("\0")
    changes = sorted(set(filter(None, tracked + untracked)))
    groups = {key: [] for key in GROUPS}
    excluded = []
    for path in changes:
        key = group(path)
        if key:
            groups[key].append(path)
        else:
            excluded.append(path)
    real_index = Path(git("rev-parse", "--git-path", "index").decode().strip())
    if not real_index.is_absolute():
        real_index = ROOT / real_index
    index_before = real_index.read_bytes() if real_index.exists() else None
    manifest = {"base": base, "upstream": git("rev-parse", "upstream/master").decode().strip(),
                "excluded_local_files": excluded, "patches": []}
    with tempfile.TemporaryDirectory(prefix="mioty-pr-index-") as temp:
        env = {**os.environ, "GIT_INDEX_FILE": str(Path(temp) / "index")}
        git("read-tree", base, env=env)
        previous = base
        for key, paths in groups.items():
            if not paths:
                continue
            git("add", "-A", "--", *paths, env=env)
            patch = git("diff", "--cached", "--binary", "--full-index", previous, env=env)
            tree = git("write-tree", env=env).decode().strip()
            target = output / (key + ".patch")
            target.write_bytes(patch)
            manifest["patches"].append({"file": target.name, "paths": paths,
                                        "sha256": hashlib.sha256(patch).hexdigest()})
            previous = tree
        expected = previous
        # Verify the complete ordered series against its exact documented base.
        git("read-tree", base, env=env)
        for item in manifest["patches"]:
            git("apply", "--cached", "--whitespace=error", "-", env=env,
                data=(output / item["file"]).read_bytes())
        actual = git("write-tree", env=env).decode().strip()
        assert actual == expected, "Patch replay differs from reviewed tree"
        manifest["verified_tree"] = actual
    assert (real_index.read_bytes() if real_index.exists() else None) == index_before, "Real index changed"
    manifest["patch_replay_passed"] = True
    manifest["real_index_unchanged"] = True
    (output / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    (output / "README.md").write_text(
        "# mioty review series\n\n"
        f"Base: `{base}`. All patches replay successfully against this base.\n\n"
        "These are cumulative review groups, not independent buildable releases. "
        "Apply all five in order on a separate branch/check-out. No commits were created. "
        "The working tree and real index were preserved.\n\n"
        "The source includes upstream SQLite write-transaction integration. "
        "The export does not change the original branch ancestry or create commits. "
        "See docs/mioty/PR_REVIEW.md for scope, validation and limitations.\n")
    print(json.dumps({"output": str(output), "patches": len(manifest["patches"]),
                      "included_files": sum(len(p) for p in groups.values()),
                      "excluded_files": len(excluded), "patch_replay_passed": True,
                      "real_index_unchanged": True}, indent=2))


if __name__ == "__main__":
    main()
