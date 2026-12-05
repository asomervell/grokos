#!/usr/bin/env python3
"""Export only distributable source; never copy Git metadata or local runtime state."""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
UPSTREAM = "95012b38d239eb24bb902412b7308bf8873d0edc"


def relative_files(root: Path, policy: dict) -> list[str]:
    tracked = subprocess.check_output(
        ["git", "ls-files", "-z"], cwd=root
    ).decode().split("\0")
    selected = set(policy["files"])
    for name in tracked:
        if any(name.startswith(tree + "/") for tree in policy["tracked_trees"]):
            selected.add(name)
    for tree in policy["source_trees"]:
        for path in (root / tree).rglob("*"):
            name = path.relative_to(root)
            if any(part in policy["excluded_parts"] for part in name.parts):
                continue
            if path.is_file() and (
                path.suffix in policy["source_suffixes"]
                or path.name in policy["source_names"]
            ):
                selected.add(name.as_posix())
    for name in selected:
        path = root / name
        if path.is_symlink() or not path.is_file():
            raise ValueError(f"Required source is missing or a symlink: {name}")
    return sorted(selected)


def transform(name: str, content: bytes) -> bytes:
    if name == "experiments/grok-native/guest/Cargo.toml":
        return content.replace(b'license = "MIT"', b'license = "Apache-2.0"')
    if name == "experiments/grok-native/desktop.py":
        return content.replace(
            b'(ROOT / "LICENSE").read_bytes()',
            b'(ROOT / "LICENSES" / "vibeOS-MIT.txt").read_bytes()',
        )
    if name == "libs/term/examples/demo.rs":
        replacements = {
            b"/".join((b"", b"Users", b"df0", b"projects", b"vibeOS")): b"/home/demo/projects/grokos",
            b"df0@vibeos": b"demo@grokos",
            b" 1 df0 staff ": b" 1 demo staff ",
            b"~/projects/vibeOS": b"~/projects/grokos",
            b"CLAUDE.md": b"README.md",
        }
        for old, new in replacements.items():
            content = content.replace(old, new)
    return content


def audit(root: Path, private_markers: list[str]) -> list[str]:
    """Report file/rule only. Never print matching credentials or personal data."""
    rules = {
        "local-home-path": re.compile(rb"/Users/[A-Za-z0-9_.-]+/"),
        "github-token": re.compile(rb"(?:gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{30,})"),
        "provider-token": re.compile(rb"sk-[A-Za-z0-9]{32,}"),
    }
    issues = []
    for path in sorted(root.rglob("*")):
        relative = path.relative_to(root)
        if relative.parts[0] in ("target", ".git"):
            continue
        if path.is_symlink():
            issues.append(f"{relative}: symlink")
            continue
        if not path.is_file():
            continue
        if any(part in (".env", "auth.json", "credentials.json", "cookies.json", "session.json") for part in relative.parts):
            issues.append(f"{relative}: private-state-filename")
        content = path.read_bytes()
        for label, pattern in rules.items():
            if pattern.search(content):
                issues.append(f"{relative}: {label}")
        for marker in private_markers:
            if marker.casefold().encode() in content.lower():
                issues.append(f"{relative}: private-marker")
                break
    return issues


def output_path(destination: Path, name: str) -> Path:
    relative = Path(name)
    if relative.is_absolute() or ".." in relative.parts:
        raise ValueError("Export receipt contains an unsafe path")
    output = destination / relative
    for path in (output, *output.parents):
        if path == destination.parent:
            break
        if path.is_symlink():
            raise ValueError(f"Export destination contains a symlink: {name}")
    return output


def export(root: Path, destination: Path, private_markers: list[str]) -> int:
    policy = json.loads((HERE / "allowlist.json").read_text())
    if destination == root or root in destination.parents:
        raise ValueError("Export destination must be outside the source checkout")
    receipt = destination / "target" / "source-export.json"
    if destination.exists() and any(destination.iterdir()) and not receipt.exists():
        raise ValueError("Nonempty destination lacks an export receipt; refusing to overwrite")
    names = relative_files(root, policy)
    generated = set(names) | {"LICENSE", "LICENSES/vibeOS-MIT.txt", "THIRD_PARTY_NOTICES.md", "UPSTREAM.md", ".gitignore"}
    if receipt.exists():
        previous = json.loads(receipt.read_text())
        for name in set(previous["files"]) - generated:
            path = output_path(destination, name)
            if path.is_file() and not path.is_symlink():
                path.unlink()
    destination.mkdir(parents=True, exist_ok=True)
    for name in names:
        output = output_path(destination, name)
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_bytes(transform(name, (root / name).read_bytes()))
        shutil.copymode(root / name, output)
    templates = {
        "Apache-2.0.txt": "LICENSE", "vibeOS-MIT.txt": "LICENSES/vibeOS-MIT.txt",
        "UPSTREAM.md": "UPSTREAM.md", "THIRD_PARTY_NOTICES.md": "THIRD_PARTY_NOTICES.md",
        "gitignore": ".gitignore",
    }
    for template, name in templates.items():
        path = output_path(destination, name)
        path.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(HERE / "templates" / template, path)
    issues = audit(destination, private_markers)
    receipt.parent.mkdir(parents=True, exist_ok=True)
    receipt.write_text(json.dumps({
        "upstream_revision": UPSTREAM,
        "files": {name: hashlib.sha256((destination / name).read_bytes()).hexdigest() for name in sorted(generated)},
        "audit_passed": not issues,
    }, indent=2) + "\n")
    if issues:
        print("Export audit failed:\n" + "\n".join(issues), file=sys.stderr)
        return 1
    print(f"Exported and audited {len(generated)} files; no Git history copied.")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path)
    parser.add_argument("--source", type=Path, default=ROOT)
    parser.add_argument("--private-marker", action="append", default=[], help="Reject this private string without printing it; not saved to disk")
    parser.add_argument("--audit-only", action="store_true")
    args = parser.parse_args()
    if args.audit_only:
        issues = audit(args.destination.resolve(), args.private_marker)
        print("\n".join(issues) if issues else "Source audit passed.")
        return int(bool(issues))
    return export(args.source.resolve(), args.destination.resolve(), args.private_marker)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        print(f"Source export failed: {error}", file=sys.stderr)
        sys.exit(1)
