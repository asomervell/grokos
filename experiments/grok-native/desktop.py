#!/usr/bin/env python3
"""Add native Grok to the normal vibeOS desktop image without changing its kernel."""

from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import struct
import subprocess
import unittest


HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
NORMAL = ROOT / "target/vibeos/release"
OUTPUT = ROOT / "target/grok-native/desktop"
GUEST = ROOT / "target/grok-native/guest-build/aarch64-unknown-none/release/grok-native-guest"
HEADER = struct.Struct("<8sIIQQQQ")
ENTRY = struct.Struct("<IIQQQ")
ALIGN = 4096
MAX_IMAGE = 64 * 1024 * 1024
MAX_ENTRIES = 1024
GROK_ENTRY = "Grok Bot, chat, /bin/grok, secrets"


def valid_path(name: str) -> bool:
    path = PurePosixPath(name)
    return bool(name) and not path.is_absolute() and "\x00" not in name and all(
        part not in ("", ".", "..") for part in name.split("/")
    )


def read_image(data: bytes) -> dict[str, bytes]:
    if len(data) < HEADER.size or len(data) > MAX_IMAGE:
        raise ValueError("Invalid system-image size")
    magic, version, count, total, entries, names, names_size = HEADER.unpack_from(data)
    if magic != b"VIBEIMG1" or version != 1 or total != len(data) or count > MAX_ENTRIES:
        raise ValueError("Invalid system-image header")
    if entries < HEADER.size or entries + count * ENTRY.size > len(data):
        raise ValueError("System-image entry table exceeds file")
    if names < entries + count * ENTRY.size or names + names_size > len(data):
        raise ValueError("System-image name table exceeds file")
    files = {}
    ranges = []
    data_start = (names + names_size + ALIGN - 1) & ~(ALIGN - 1)
    for index in range(count):
        name_offset, name_size, offset, size, reserved = ENTRY.unpack_from(data, entries + index * ENTRY.size)
        if name_offset + name_size > names_size or reserved != 0:
            raise ValueError("Invalid system-image entry")
        try:
            name = data[names + name_offset:names + name_offset + name_size].decode("utf-8")
        except UnicodeDecodeError as error:
            raise ValueError("Invalid system-image path encoding") from error
        if not valid_path(name) or name in files:
            raise ValueError("Invalid or duplicate system-image path")
        if offset < data_start or offset % ALIGN or offset + size > len(data):
            raise ValueError("System-image file exceeds data area")
        if size and any(offset < end and offset + size > start for start, end in ranges):
            raise ValueError("Overlapping system-image file data")
        ranges.append((offset, offset + size))
        files[name] = data[offset:offset + size]
    return files


def pack_image(files: dict[str, bytes]) -> bytes:
    if len(files) > MAX_ENTRIES:
        raise ValueError("Too many system-image files")
    entries = ALIGN
    names = entries + len(files) * ENTRY.size
    names_size = sum(len(name.encode("utf-8")) for name in files)
    data_start = (names + names_size + ALIGN - 1) & ~(ALIGN - 1)
    offsets = []
    total = data_start
    for name, contents in files.items():
        if not valid_path(name):
            raise ValueError("Invalid image path")
        offsets.append(total)
        total = (total + len(contents) + ALIGN - 1) & ~(ALIGN - 1)
    if total > MAX_IMAGE:
        raise ValueError("System image exceeds the 64 MiB packaging limit")
    image = bytearray(total)
    HEADER.pack_into(image, 0, b"VIBEIMG1", 1, len(files), total, entries, names, names_size)
    name_offset = 0
    for index, ((name, contents), offset) in enumerate(zip(files.items(), offsets)):
        encoded = name.encode("utf-8")
        ENTRY.pack_into(image, entries + index * ENTRY.size, name_offset, len(encoded), offset, len(contents), 0)
        image[names + name_offset:names + name_offset + len(encoded)] = encoded
        image[offset:offset + len(contents)] = contents
        name_offset += len(encoded)
    return bytes(image)


def strip_elf(data: bytes) -> bytes:
    if len(data) < 64 or len(data) > MAX_IMAGE or data[:7] != b"\x7fELF\x02\x01\x01":
        raise ValueError("Guest must be a little-endian executable ELF64")
    kind, machine = struct.unpack_from("<HH", data, 16)
    offset = struct.unpack_from("<Q", data, 32)[0]
    size, count = struct.unpack_from("<HH", data, 54)
    if kind != 2 or machine != 183 or size != 56 or not 0 < count <= 128:
        raise ValueError("Guest must be an AArch64 executable")
    header_end = offset + count * size
    if header_end > len(data):
        raise ValueError("Guest ELF program table exceeds file")
    end = header_end
    loaded = False
    for index in range(count):
        header = offset + index * size
        if struct.unpack_from("<I", data, header)[0] != 1:
            continue
        loaded = True
        start = struct.unpack_from("<Q", data, header + 8)[0]
        length = struct.unpack_from("<Q", data, header + 32)[0]
        if start + length > len(data):
            raise ValueError("Guest ELF segment exceeds file")
        end = max(end, start + length)
    if not loaded:
        raise ValueError("Guest ELF has no loadable segment")
    result = bytearray(data[:end])
    result[40:48] = bytes(8)
    result[58:64] = bytes(6)
    return bytes(result)


def launcher_config(contents: bytes) -> bytes:
    text = contents.decode("utf-8")
    lines = []
    for line in text.splitlines():
        fields = [part.strip() for part in line.split("#", 1)[0].split(",", 3)]
        if len(fields) >= 3 and fields[2] == "/bin/grok":
            continue
        lines.append(line)
    return ("\n".join(lines).rstrip("\n") + "\n" + GROK_ENTRY + "\n").encode("utf-8")


def digest(contents: bytes) -> str:
    return hashlib.sha256(contents).hexdigest()


def entry(name: str, contents: bytes) -> dict:
    return {"path": name, "bytes": len(contents), "sha256": digest(contents)}


def build(args: argparse.Namespace) -> None:
    if args.guest_elf.resolve() == GUEST.resolve():
        subprocess.run(["cargo", "build", "--manifest-path", str(HERE / "guest/Cargo.toml"),
                        "--target", "aarch64-unknown-none", "--release", "--locked", "-j", "2",
                        "--target-dir", str(ROOT / "target/grok-native/guest-build")],
                       cwd=ROOT, check=True)
    if not args.skip_normal_build:
        subprocess.run(["cargo", "xtask", "build", "--release"], cwd=ROOT, check=True)
    normal_kernel = (NORMAL / "kernel.bin").read_bytes()
    normal_image = (NORMAL / "system.img").read_bytes()
    files = read_image(normal_image)
    if not {"bin/init", "bin/compositor", "bin/terminal", "etc/apps.conf"}.issubset(files):
        raise RuntimeError("Expected the complete normal vibeOS desktop image")
    original = dict(files)
    guest = strip_elf(args.guest_elf.resolve().read_bytes())
    files["bin/grok"] = guest
    files["etc/apps.conf"] = launcher_config(files["etc/apps.conf"])
    system = pack_image(files)
    verified = read_image(system)
    if any(verified.get(name) != contents for name, contents in original.items()
           if name not in {"bin/grok", "etc/apps.conf"}):
        raise RuntimeError("Normal desktop content changed unexpectedly")
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    (output / "kernel.bin").write_bytes(normal_kernel)
    (output / "system.img").write_bytes(system)
    (output / "LICENSE-vibeOS").write_bytes((ROOT / "LICENSES" / "vibeOS-MIT.txt").read_bytes())
    manifest = {
        "format": "normal vibeOS desktop with native Grok v1",
        "kernel": entry("kernel.bin", normal_kernel), "system": entry("system.img", system),
        "boot_payload_bytes": len(normal_kernel) + len(system),
        "base_kernel_sha256": digest(normal_kernel), "kernel_unchanged": True,
        "base_system_sha256": digest(normal_image), "base_system_bytes": len(normal_image),
        "normal_desktop_files_preserved": len(original) - int("etc/apps.conf" in original) - int("bin/grok" in original),
        "launcher_entry": GROK_ENTRY, "grok": entry("bin/grok", guest),
        "files": [entry(name, contents) for name, contents in files.items()],
        "contains_credentials": False, "persistent_disk_copied": False,
    }
    (output / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print(f"Normal desktop + Grok: kernel {len(normal_kernel):,} bytes; system {len(system):,} bytes; Grok {len(guest):,} bytes")
    print(f"Retained desktop runtime: {output}")


class ImageTests(unittest.TestCase):
    def test_image_roundtrip_preserves_every_file_and_adds_only_grok_changes(self):
        original = {"bin/init": b"\x7fELF\0\xff", "etc/apps.conf": b"Files, folder, /bin/files\n", "fonts/ui.ttf": b"font"}
        self.assertEqual(read_image(pack_image(original)), original)
        merged = dict(original, **{"bin/grok": b"native", "etc/apps.conf": launcher_config(original["etc/apps.conf"])})
        returned = read_image(pack_image(merged))
        self.assertEqual(returned["bin/init"], original["bin/init"])
        self.assertEqual(returned["fonts/ui.ttf"], original["fonts/ui.ttf"])
        self.assertIn(b"Files, folder, /bin/files\n", returned["etc/apps.conf"])
        self.assertIn(GROK_ENTRY.encode(), returned["etc/apps.conf"])

    def test_parser_rejects_corrupt_sizes_paths_and_overlap(self):
        with self.assertRaises(ValueError):
            read_image(b"not an image")
        with self.assertRaises(ValueError):
            pack_image({"../private": b"x"})
        image = bytearray(pack_image({"bin/init": b"a", "etc/hosts": b"b"}))
        first = ENTRY.unpack_from(image, ALIGN)
        second = ENTRY.unpack_from(image, ALIGN + ENTRY.size)
        ENTRY.pack_into(image, ALIGN + ENTRY.size, second[0], second[1], first[2], second[3], 0)
        with self.assertRaisesRegex(ValueError, "Overlapping"):
            read_image(bytes(image))

    def test_launcher_replacement_is_idempotent_and_preserves_other_entries(self):
        initial = b"# Keep comments\nFiles, folder, /bin/files\nOld Grok, note, /bin/grok\n"
        updated = launcher_config(initial)
        self.assertEqual(launcher_config(updated), updated)
        self.assertIn(b"# Keep comments\nFiles, folder, /bin/files\n", updated)
        self.assertEqual(updated.count(b"/bin/grok"), 1)

    def test_elf_stripping_keeps_loadable_content_and_rejects_bad_ranges(self):
        data = bytearray(256)
        data[:7] = b"\x7fELF\x02\x01\x01"
        struct.pack_into("<HH", data, 16, 2, 183)
        struct.pack_into("<Q", data, 32, 64)
        struct.pack_into("<HH", data, 54, 56, 1)
        struct.pack_into("<I", data, 64, 1)
        struct.pack_into("<Q", data, 72, 128)
        struct.pack_into("<Q", data, 96, 4)
        data[128:132] = b"code"
        stripped = strip_elf(bytes(data))
        self.assertEqual(len(stripped), 132)
        self.assertEqual(stripped[128:], b"code")
        struct.pack_into("<Q", data, 96, 1024)
        with self.assertRaisesRegex(ValueError, "segment exceeds"):
            strip_elf(bytes(data))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--skip-normal-build", action="store_true", help="reuse the retained normal release image")
    parser.add_argument("--guest-elf", type=Path, default=GUEST)
    parser.add_argument("--output", type=Path, default=OUTPUT)
    parser.add_argument("--self-test", action="store_true", help="test image merge/validation without building or launching anything")
    args = parser.parse_args()
    if args.self_test:
        suite = unittest.defaultTestLoader.loadTestsFromTestCase(ImageTests)
        if not unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful():
            raise SystemExit(1)
    else:
        build(args)


if __name__ == "__main__":
    main()
