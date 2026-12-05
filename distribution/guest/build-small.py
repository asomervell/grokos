#!/usr/bin/env python3
"""Rebuild every full-desktop executable with a size-focused release profile."""
from __future__ import annotations

import argparse
import gzip
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[2]
TARGET = "aarch64-unknown-none"


def command(args: list[str], env: dict[str, str]) -> None:
    subprocess.run(args, cwd=ROOT, env=env, check=True)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", type=Path, required=True, help="Full desktop directory containing kernel.bin and system.img")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--target-dir", type=Path, default=ROOT / "target/grokos-guest-size/build")
    parser.add_argument("--opt", choices=["s", "z"], default="s")
    parser.add_argument("--jobs", type=int, default=3)
    parser.add_argument("--guest-manifest", type=Path, default=ROOT / "experiments/grok-native/guest/Cargo.toml")
    args = parser.parse_args()
    if not 1 <= args.jobs <= 8:
        parser.error("jobs must be between 1 and 8")
    base, output, target = args.base.resolve(), args.output.resolve(), args.target_dir.resolve()
    if base == output:
        parser.error("output must differ from the reference desktop")
    spec = importlib.util.spec_from_file_location("desktop_image", ROOT / "experiments/grok-native/desktop.py")
    image = importlib.util.module_from_spec(spec)
    assert spec and spec.loader
    spec.loader.exec_module(image)
    reference = image.read_image((base / "system.img").read_bytes())
    original_names = set(reference)
    files = dict(reference)
    metadata = json.loads(subprocess.check_output(["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"], cwd=ROOT))
    programs = []
    packages = []
    for package in metadata["packages"]:
        manifest = Path(package["manifest_path"])
        if manifest.parent.parent != ROOT / "user":
            continue
        bins = [item["name"] for item in package["targets"] if "bin" in item["kind"] and "bin/" + item["name"] in files]
        if bins:
            packages.append(package["name"])
            programs.extend(bins)
    expected = {name for name in files if name.startswith("bin/")}
    rebuilt = {"bin/" + name for name in programs}
    if "bin/grok" in files:
        rebuilt.add("bin/grok")
    if expected != rebuilt:
        raise RuntimeError("No build recipe for desktop executables: " + ", ".join(sorted(expected - rebuilt)))
    env = dict(os.environ)
    env["CARGO_PROFILE_RELEASE_OPT_LEVEL"] = args.opt
    env["CARGO_PROFILE_RELEASE_DEBUG"] = "0"
    cargo_home = Path(env.get("CARGO_HOME", Path.home() / ".cargo")).resolve()
    flags = ["-C", "link-arg=-zmax-page-size=4096", "-C", "link-arg=-zseparate-loadable-segments", "-C", "force-unwind-tables=no", "--remap-path-prefix=" + str(ROOT) + "=/src/grokos", "--remap-path-prefix=" + str(cargo_home) + "=/cargo"]
    shared = ["--release", "--locked", "--target", TARGET, "--target-dir", str(target), "-j", str(args.jobs), "--config", "target.aarch64-unknown-none.rustflags=" + json.dumps(flags)]
    cargo = ["cargo", "build", *shared, "--bins"]
    for package in sorted(packages):
        cargo.extend(["-p", package])
    command(cargo, env)
    for name in programs:
        files["bin/" + name] = image.strip_elf((target / TARGET / "release" / name).read_bytes())
    if "bin/grok" in files:
        command(["cargo", "build", "--manifest-path", str(args.guest_manifest.resolve()), *shared, "--bins"], env)
        files["bin/grok"] = image.strip_elf((target / TARGET / "release/grok-native-guest").read_bytes())
    if set(files) != original_names:
        raise RuntimeError("The optimized image changed the full desktop file set")
    for name, data in reference.items():
        if not name.startswith("bin/") and files[name] != data:
            raise RuntimeError("The optimized image changed a desktop asset: " + name)
    packed = image.pack_image(files)
    if image.read_image(packed) != files:
        raise RuntimeError("Optimized image failed round-trip verification")
    kernel = (base / "kernel.bin").read_bytes()
    for name, data in [("kernel.bin", kernel), ("system.img", packed)]:
        if re.search(rb"/Users/|/home/[^/\x00]+/", data):
            raise RuntimeError(name + " contains an unremapped personal build path")
    output.mkdir(parents=True, exist_ok=True)
    (output / "system.img").write_bytes(packed)
    (output / "kernel.bin").write_bytes(kernel)
    for name in ["LICENSE-vibeOS"]:
        if (base / name).is_file():
            shutil.copy2(base / name, output / name)
    measured = lambda data: {"bytes": len(data), "gzip_bytes": len(gzip.compress(data, compresslevel=9, mtime=0)), "sha256": hashlib.sha256(data).hexdigest()}
    report = {"format": "full GrokOS desktop size comparison", "optimization": args.opt, "kernel_unchanged": True, "file_count": len(files), "executables_rebuilt": len(programs) + int("bin/grok" in files), "kernel": measured(kernel), "system": measured(packed), "reference_system": measured((base / "system.img").read_bytes()), "files": [{"path": name, **measured(data)} for name, data in files.items()]}
    (output / "manifest.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps({key: value for key, value in report.items() if key != "files"}, indent=2))


if __name__ == "__main__":
    main()
