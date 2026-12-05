#!/usr/bin/env python3
"""Collect OS, font, Rust dependency, and runtime notices for the Mac bundle."""
import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess


def collect(root, runtime, destination):
    root, runtime, destination = map(lambda p: Path(p).resolve(), (root, runtime, destination))
    if not (runtime / "NOTICE.txt").is_file():
        raise ValueError("The runtime's complete generated license directory is required")
    destination.mkdir(parents=True, exist_ok=True)
    for name in ("LICENSE", "THIRD_PARTY_NOTICES.md", "UPSTREAM.md"):
        shutil.copy2(root / name, destination / name)
    shutil.copytree(root / "LICENSES", destination / "OS", dirs_exist_ok=True)
    shutil.copytree(runtime, destination / "Runtime", dirs_exist_ok=True)
    shutil.copy2(root / "assets/brand/NOTICE.md", destination / "Grok-Bot-brand-NOTICE.md")
    fonts = destination / "Fonts"
    fonts.mkdir(exist_ok=True)
    for source in (root / "assets/fonts").glob("OFL-*.txt"):
        shutil.copy2(source, fonts / source.name)
    packages = {}
    for manifest in ("Cargo.toml", "experiments/grok-native/guest/Cargo.toml"):
        data = json.loads(subprocess.check_output([
            "cargo", "metadata", "--locked", "--format-version", "1", "--manifest-path", str(root / manifest)
        ], cwd=root))
        for package in data["packages"]:
            if package["source"]:
                packages[(package["name"], package["version"])] = package
    index = []
    for (name, version), package in sorted(packages.items()):
        if not re.fullmatch(r"[A-Za-z0-9_.+-]+", name + version):
            raise ValueError("Invalid dependency name")
        source = Path(package["manifest_path"]).parent
        files = [p for p in source.iterdir() if p.is_file() and p.name.upper().startswith(("LICENSE", "COPYING", "NOTICE"))]
        if not files:
            raise ValueError("Missing license text: " + name)
        output = destination / "Rust" / (name + "-" + version)
        output.mkdir(parents=True, exist_ok=True)
        for file in files:
            shutil.copy2(file, output / file.name)
        index.append({"name": name, "version": version, "license": package["license"]})
    (destination / "Rust/dependencies.json").write_text(json.dumps(index, indent=2) + "\n")
    print(f"Collected OS, font, runtime, and {len(index)} Rust dependency notices")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", required=True, type=Path)
    parser.add_argument("--runtime", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    collect(args.source, args.runtime, args.output)
