#!/usr/bin/env python3
"""Download and verify the complete corresponding runtime sources."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tarfile

recipe = Path(__file__).resolve().parent
root = Path(sys.argv[1]).resolve()
root.mkdir(parents=True, exist_ok=True)
entries = [{"name": "qemu", "version": "11.1.4", "file": "qemu-11.1.4.tar.xz",
            "url": "https://download.qemu.org/qemu-11.1.4.tar.xz",
            "sha256": "2ec793f6eb71425797906837e05f7539df2ba580810d5bcfcbb06f2dc9b07458"},
           *json.loads((recipe / "dependencies.json").read_text())]
for entry in entries:
    archive = root / entry["file"]
    if not archive.exists():
        subprocess.run(["curl", "-fL", "--retry", "2", "-o", str(archive), entry["url"]], check=True)
    if hashlib.sha256(archive.read_bytes()).hexdigest() != entry["sha256"]:
        raise SystemExit("SHA-256 mismatch: " + archive.name)
    with tarfile.open(archive) as source:
        directory = root / source.getmembers()[0].name.split("/")[0]
        if not directory.exists():
            source.extractall(root, filter="data")
