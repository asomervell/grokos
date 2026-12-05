#!/usr/bin/env python3
"""Make an opt-in, fictional-account image for native screenshots, never the release app."""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--guest", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if args.guest.resolve() == args.output.resolve():
        parser.error("Demo output must be separate from the production guest")
    spec = importlib.util.spec_from_file_location("desktop_image", ROOT / "experiments/grok-native/desktop.py")
    image = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(image)
    manifest = json.loads((args.guest / "manifest.json").read_text())
    kernel = (args.guest / "kernel.bin").read_bytes()
    original = (args.guest / "system.img").read_bytes()
    for name, value in (("kernel", kernel), ("system", original)):
        if hashlib.sha256(value).hexdigest() != manifest[name]["sha256"]:
            raise ValueError("Guest hash mismatch: " + name)
    files = image.read_image(original)
    files["bin/grok-demo"] = files["bin/grok"]
    files["etc/apps.conf"] += b"\nGrok Demo, chat, /bin/grok-demo\n"
    system = image.pack_image(files)
    if image.read_image(system) != files:
        raise ValueError("Demo image failed round-trip check")
    args.output.mkdir(parents=True, exist_ok=True)
    (args.output / "kernel.bin").write_bytes(kernel)
    (args.output / "system.img").write_bytes(system)
    report = {
        "fictional_demo": True,
        "boot_argument": "autostart=/bin/grok-demo",
        "kernel": image.entry("kernel.bin", kernel),
        "system": image.entry("system.img", system),
    }
    (args.output / "manifest.json").write_text(json.dumps(report, indent=2) + "\n")
    print("Created separate offline demo image; boot with autostart=/bin/grok-demo")


if __name__ == "__main__":
    main()
