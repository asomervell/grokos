#!/usr/bin/env python3
"""Build one self-contained Apple Silicon GrokOS.app and compressed drag-install DMG."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
BUNDLE_ID = "org.grokos.app"
MINIMUM_MACOS = "13.0"


def run(*args, **kwargs):
    return subprocess.run([str(arg) for arg in args], check=True, **kwargs)


def output(*args):
    return run(*args, capture_output=True, text=True).stdout


def sha256(path):
    with Path(path).open("rb") as source:
        digest = hashlib.sha256()
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def check_private_paths(directory):
    """Reject compiler and temporary-directory paths before signing public bytes."""
    forbidden = (b"/Users/", b"/private/var/folders/", b"/var/folders/")
    for path in Path(directory).rglob("*"):
        if path.is_file():
            with path.open("rb") as source:
                tail = b""
                for chunk in iter(lambda: source.read(1024 * 1024), b""):
                    data = tail + chunk
                    if any(marker in data for marker in forbidden):
                        raise ValueError(f"Private build path in release payload: {path.relative_to(directory)}")
                    tail = data[-64:]


def guest_files(guest):
    """Only immutable boot files may enter a release; never copy a workspace tree."""
    guest = Path(guest)
    manifest = json.loads((guest / "manifest.json").read_text())
    if manifest.get("fictional_demo"):
        raise ValueError("Fictional demo images cannot be packaged as a production app")
    files = {}
    for name, key in (("kernel.bin", "kernel"), ("system.img", "system")):
        path = guest / name
        if not path.is_file() or path.is_symlink() or sha256(path) != manifest[key]["sha256"]:
            raise ValueError(f"Guest image failed hash verification: {name}")
        files[name] = path
    return files


def linked_libraries(path):
    return [line.strip().split(" (", 1)[0] for line in output("otool", "-L", path).splitlines()[1:] if line.strip()]


def rpaths(path):
    lines = output("otool", "-l", path).splitlines()
    found = []
    for index, line in enumerate(lines):
        if line.strip() == "cmd LC_RPATH":
            for detail in lines[index + 1:index + 5]:
                match = re.match(r"\s*path (.*?) \(offset", detail)
                if match:
                    found.append(match.group(1))
                    break
    return found


def system_library(name):
    return name.startswith(("/System/Library/", "/usr/lib/"))


def resolve_library(name, owner, executable):
    if system_library(name):
        return None
    prefixes = {"@loader_path": owner.parent, "@executable_path": executable.parent}
    for prefix, base in prefixes.items():
        if name.startswith(prefix + "/"):
            path = base / name[len(prefix) + 1:]
            if path.is_file():
                return path.resolve()
    if name.startswith("@rpath/"):
        for entry in rpaths(owner) + rpaths(executable):
            for prefix, base in prefixes.items():
                entry = entry.replace(prefix, str(base))
            path = Path(entry) / name[len("@rpath/"):]
            if path.is_file():
                return path.resolve()
    elif Path(name).is_absolute() and Path(name).is_file():
        return Path(name).resolve()
    raise ValueError(f"Unresolved runtime dependency: {name}")


def dependency_closure(executable):
    executable = Path(executable).resolve()
    pending = [executable]
    links = {}
    while pending:
        source = pending.pop()
        if source in links:
            continue
        dependencies = {}
        for name in linked_libraries(source):
            path = resolve_library(name, source, executable)
            if path is not None and path != source:
                dependencies[name] = path
                pending.append(path)
        links[source] = dependencies
    return links


def thin_copy(source, destination):
    architectures = output("lipo", "-archs", source).strip().split()
    if "arm64" not in architectures:
        raise ValueError("The release runtime must include an arm64 slice")
    load_commands = output("otool", "-arch", "arm64", "-l", source)
    minimum = re.search(r"\bminos (\d+(?:\.\d+)*)", load_commands)
    if not minimum:
        minimum = re.search(r"cmd LC_VERSION_MIN_MACOSX\s+cmdsize \d+\s+version (\d+(?:\.\d+)*)", load_commands)
    if not minimum:
        raise ValueError("Runtime does not declare a macOS deployment target")
    version = lambda text: tuple(int(part) for part in text.split(".")) + (0, 0)
    if version(minimum.group(1))[:3] > version(MINIMUM_MACOS)[:3]:
        raise ValueError(f"Runtime requires macOS {minimum.group(1)}; release targets {MINIMUM_MACOS}")
    destination.parent.mkdir(parents=True, exist_ok=True)
    if len(architectures) == 1:
        shutil.copy2(source, destination)
    else:
        run("lipo", source, "-thin", "arm64", "-output", destination)
    destination.chmod(0o755)
    run("strip", "-S", "-x", destination)


def bundle_runtime(source, runtime):
    source = Path(source).resolve()
    links = dependency_closure(source)
    binary = runtime / "Contents/MacOS/qemu-system-aarch64"
    frameworks = runtime / "Contents/Frameworks"
    destinations = {source: binary}
    for library in links:
        if library == source:
            continue
        destination = frameworks / library.name
        collision = next((previous for previous, target in destinations.items() if target == destination), None)
        if collision and sha256(collision) != sha256(library):
            raise ValueError(f"Runtime dependency name collision: {library.name}")
        destinations[library] = destination
    for library, destination in destinations.items():
        thin_copy(library, destination)
        if library != source:
            run("install_name_tool", "-id", "@rpath/" + destination.name, destination)
        for name, linked in links[library].items():
            target = destinations[linked].name
            relative = "@executable_path/../Frameworks/" if library == source else "@loader_path/"
            run("install_name_tool", "-change", name, relative + target, destination)
        for entry in rpaths(destination):
            if entry.startswith("/") and not system_library(entry):
                run("install_name_tool", "-delete_rpath", entry, destination)
    for destination in destinations.values():
        unexpected = [name for name in linked_libraries(destination) if name.startswith("/") and not system_library(name)]
        if unexpected:
            raise ValueError("Bundled runtime still links outside the app")
    return binary, sorted(set(destinations.values()))


def write_plist(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(plistlib.dumps(value))


def bundle_info(executable, identifier, version, accessory=False):
    return {"CFBundleExecutable": executable, "CFBundleIdentifier": identifier,
            "CFBundleName": "GrokOS", "CFBundleDisplayName": "GrokOS", "CFBundlePackageType": "APPL",
            "CFBundleVersion": version, "CFBundleShortVersionString": version,
            "CFBundleIconFile": "GrokOS.icns", "LSMinimumSystemVersion": MINIMUM_MACOS,
            "LSArchitecturePriority": ["arm64"], "NSHighResolutionCapable": True,
            "LSUIElement": accessory, "NSAppTransportSecurity": {"NSAllowsLocalNetworking": True}}


def make_icon(build):
    tool = build / "make-icon"
    run("xcrun", "clang", "-arch", "arm64", "-mmacosx-version-min=" + MINIMUM_MACOS,
        "-Os", "-fobjc-arc", "-ffile-prefix-map=" + str(ROOT) + "=/src", "-framework", "Cocoa",
        HERE / "launcher/icon.m", "-o", tool)
    iconset = build / "GrokOS.iconset"
    iconset.mkdir()
    full = build / "icon.png"
    run(tool, full)
    for size in (16, 32, 128, 256, 512):
        for scale in (1, 2):
            target = iconset / f"icon_{size}x{size}{'@2x' if scale == 2 else ''}.png"
            run("sips", "-z", size * scale, size * scale, full, "--out", target, capture_output=True)
    icon = build / "GrokOS.icns"
    run("iconutil", "-c", "icns", iconset, "-o", icon)
    return icon


def sign(path, identity, entitlements=None):
    args = ["codesign", "--force", "--sign", identity]
    if path.suffix != ".dmg":
        args += ["--options", "runtime"]
    if identity != "-":
        args += ["--timestamp"]
    if entitlements:
        args += ["--entitlements", entitlements]
    run(*args, path)


def sign_app(app, binaries, identity, temporary):
    runtime = app / "Contents/Resources/Runtime.app"
    entitlement = temporary / "hypervisor.plist"
    write_plist(entitlement, {"com.apple.security.hypervisor": True})
    runtime_binary = runtime / "Contents/MacOS/qemu-system-aarch64"
    for binary in binaries:
        if binary != runtime_binary:
            sign(binary, identity)
    sign(runtime, identity, entitlement)
    sign(app, identity)
    run("codesign", "--verify", "--deep", "--strict", app)


def create_dmg(app, directory, identity):
    """Measure all practical built-in compression choices, then retain the smallest."""
    with tempfile.TemporaryDirectory(prefix="grokos-dmg-", dir=directory) as temporary:
        temporary = Path(temporary)
        source = temporary / "volume"
        source.mkdir()
        shutil.copytree(app, source / app.name, symlinks=True)
        (source / "Applications").symlink_to("/Applications")
        choices = {}
        for mode in ("ULMO", "UDZO", "ULFO"):
            image = temporary / (mode + ".dmg")
            command = ["hdiutil", "create", "-quiet", "-ov", "-fs", "HFS+", "-volname", "GrokOS", "-srcfolder", source,
                       "-format", mode]
            if mode == "UDZO":
                command += ["-imagekey", "zlib-level=9"]
            run(*command, image)
            run("hdiutil", "verify", image, capture_output=True)
            choices[mode] = image.stat().st_size
        selected = min(choices, key=choices.get)
        result = directory / "GrokOS-arm64.dmg"
        shutil.copy2(temporary / (selected + ".dmg"), result)
    if identity != "-":
        sign(result, identity)
    run("hdiutil", "verify", result, capture_output=True)
    mounted = plistlib.loads(run("hdiutil", "attach", "-readonly", "-nobrowse", "-plist", result,
                                capture_output=True).stdout)
    mountpoints = [entry["mount-point"] for entry in mounted["system-entities"] if "mount-point" in entry]
    devices = [entry["dev-entry"] for entry in mounted["system-entities"] if "dev-entry" in entry]
    try:
        if len(mountpoints) != 1:
            raise ValueError("The distribution image did not mount as one volume")
        mountpoint = Path(mountpoints[0])
        if not (mountpoint / "GrokOS.app/Contents/MacOS/GrokOS").is_file():
            raise ValueError("The mounted distribution is missing GrokOS.app")
        if not (mountpoint / "Applications").is_symlink():
            raise ValueError("The mounted distribution is missing its Applications shortcut")
        run("codesign", "--verify", "--deep", "--strict", mountpoint / "GrokOS.app")
    finally:
        if devices:
            run("hdiutil", "detach", "-quiet", devices[0])
    return result, selected, choices


def build(args):
    directory = Path(args.output).resolve()
    directory.mkdir(parents=True, exist_ok=True)
    files = guest_files(args.guest)
    licenses = Path(args.licenses).resolve()
    if not licenses.is_dir() or not any(licenses.iterdir()):
        raise ValueError("Supply the release's complete upstream and runtime license notices with --licenses")
    with tempfile.TemporaryDirectory(prefix="grokos-build-", dir=directory) as temporary:
        temporary = Path(temporary)
        app = temporary / "GrokOS.app"
        contents = app / "Contents"
        resources = contents / "Resources"
        (contents / "MacOS").mkdir(parents=True)
        resources.mkdir()
        executable = contents / "MacOS/GrokOS"
        run("xcrun", "clang", "-arch", "arm64", "-mmacosx-version-min=" + MINIMUM_MACOS,
            "-Os", "-fobjc-arc", "-ffile-prefix-map=" + str(ROOT) + "=/src", "-Wall", "-Wextra", "-Werror",
            "-framework", "Cocoa", HERE / "launcher/main.m", "-o", executable)
        run("strip", "-S", "-x", executable)
        run(executable, "--self-test")
        for name, source in files.items():
            shutil.copy2(source, resources / name)
        write_plist(resources / "Boot.plist", {name: sha256(path) for name, path in files.items()})
        shutil.copytree(licenses, resources / "Licenses", symlinks=False)
        runtime = resources / "Runtime.app"
        _, binaries = bundle_runtime(args.runtime, runtime)
        write_plist(contents / "Info.plist", bundle_info("GrokOS", BUNDLE_ID, args.version, True))
        write_plist(runtime / "Contents/Info.plist", bundle_info("qemu-system-aarch64", "org.grokos.runtime", args.version))
        icon = make_icon(temporary)
        for destination in (resources / icon.name, runtime / "Contents/Resources" / icon.name):
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(icon, destination)
        check_private_paths(app)
        sign_app(app, binaries, args.identity, temporary)
        final = directory / app.name
        if final.exists():
            old = plistlib.loads((final / "Contents/Info.plist").read_bytes())
            if old.get("CFBundleIdentifier") != BUNDLE_ID:
                raise ValueError("Refusing to replace an unrelated app")
            shutil.rmtree(final)
        shutil.move(app, final)
    report = {"version": args.version, "architecture": "arm64", "minimum_macos": MINIMUM_MACOS,
              "app_bytes": sum(path.stat().st_size for path in final.rglob("*") if path.is_file()),
              "guest_bytes": sum(path.stat().st_size for path in files.values()),
              "signed": args.identity != "-", "runtime_libraries": len(binaries) - 1,
              "launcher_bytes": (final / "Contents/MacOS/GrokOS").stat().st_size}
    if args.dmg:
        image, mode, choices = create_dmg(final, directory, args.identity)
        report.update(dmg=image.name, dmg_bytes=image.stat().st_size, dmg_sha256=sha256(image), compression=mode,
                      compression_candidates_bytes=choices)
    (directory / "release.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report, indent=2))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runtime", required=True, type=Path)
    parser.add_argument("--guest", type=Path, default=ROOT / "target/grok-native/desktop")
    parser.add_argument("--licenses", type=Path, default=ROOT / "LICENSES")
    parser.add_argument("--output", type=Path, default=ROOT / "target/grokos-dist")
    parser.add_argument("--version", default="0.1.0")
    parser.add_argument("--identity", default="-", help="Developer ID identity or '-' for local ad-hoc testing")
    parser.add_argument("--dmg", action="store_true")
    args = parser.parse_args()
    if not re.fullmatch(r"\d+\.\d+\.\d+", args.version):
        parser.error("Version must have three numeric components")
    build(args)


if __name__ == "__main__":
    main()
