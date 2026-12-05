#!/usr/bin/env python3
"""Preserve exact source, licenses and rebuilding instructions with the release."""
import hashlib
import json
from pathlib import Path
import shutil
import sys
import tarfile

root = Path(sys.argv[1]).resolve()
recipe = Path(__file__).resolve().parent
sources = root / "sources"
licenses = root / "licenses"
licenses.mkdir(exist_ok=True)
qemu = sources / "qemu-11.1.4"
if not qemu.exists():
    qemu = root / "qemu-11.1.4"
license_files = {
    "QEMU-COPYING": qemu / "COPYING",
    "QEMU-COPYING.LIB": qemu / "COPYING.LIB",
    "GLib-COPYING": sources / "glib-2.90.2/COPYING",
    "proxy-libintl-COPYING": sources / "glib-2.90.2/subprojects/proxy-libintl-0.5/COPYING",
    "libslirp-LICENSE": sources / "libslirp-v4.9.7/LICENSE",
    "pixman-COPYING": sources / "pixman-0.46.4/COPYING",
    "PCRE2-LICENCE": sources / "pcre2-10.49/LICENCE.md",
    "libfdt-BSD-2-Clause": sources / "dtc-1.8.1/BSD-2-Clause",
    "libfdt-README.license": sources / "dtc-1.8.1/README.license",
}
for name, source in license_files.items():
    shutil.copyfile(source, licenses / name)
shutil.copytree(sources / "glib-2.90.2/LICENSES", licenses / "GLib-LICENSES", dirs_exist_ok=True)
shutil.copyfile(recipe / "dependencies.json", licenses / "dependencies.json")
(licenses / "README.txt").write_text(
    "GrokOS bundles QEMU 11.1.4 (GPL-2.0-or-later) as a separate executable.\n"
    "Its static libraries are GLib (LGPL-2.1-or-later), libslirp (BSD-3-Clause),\n"
    "pixman (MIT), PCRE2 (BSD-3-Clause WITH PCRE2-exception), libfdt (BSD-2-Clause option), and\n"
    "GLib's bundled proxy-libintl stub (LGPL-2.0-or-later).\n"
    "Copyright notices and full license terms follow in this directory.\n"
    "The matching release includes grokos-runtime-sources.tar: complete pinned\n"
    "source archives, checksums, build scripts and Cocoa title patch. Rebuild\n"
    "with runtime/build.sh to modify or relink the runtime and its libraries.\n")
shutil.copyfile(licenses / "README.txt", licenses / "NOTICE.txt")
archive = root / "grokos-runtime-sources.tar"
qemu_archive = sources / "qemu-11.1.4.tar.xz"
if not qemu_archive.exists():
    qemu_archive = root / qemu_archive.name
entries = [qemu_archive, *[sources / entry["file"] for entry in json.loads((recipe / "dependencies.json").read_text())]]
def public_metadata(info):
    if "__pycache__" in Path(info.name).parts:
        return None
    info.uid = info.gid = 0
    info.uname = info.gname = ""
    info.mtime = 0
    return info

with tarfile.open(archive, "w") as output:
    for source in entries:
        output.add(source, arcname="sources/" + source.name, recursive=False, filter=public_metadata)
    output.add(recipe, arcname="runtime", filter=public_metadata)
    output.add(licenses, arcname="licenses", filter=public_metadata)
    checksums = "".join(hashlib.sha256(path.read_bytes()).hexdigest() + "  sources/" + path.name + "\n" for path in entries)
    data = checksums.encode()
    info = tarfile.TarInfo("SHA256SUMS")
    info.size = len(data)
    import io
    output.addfile(info, io.BytesIO(data))
print(archive)
