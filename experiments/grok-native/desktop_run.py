#!/usr/bin/env python3
"""Open the full vibeOS desktop in QEMU, with native Grok in its launcher."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import socket
import subprocess
import sys
import time
from urllib.parse import parse_qsl, urlsplit
from urllib.request import urlopen


HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
RUNTIME = ROOT / "target/grok-native/desktop"
SESSION = ROOT / "target/grok-native/desktop-session"
DISK = ROOT / "target/grok-native/session/workspace.img"


def qemu_executable():
    installed = Path(shutil.which("qemu-system-aarch64") or "").resolve()
    if not installed.is_file():
        raise RuntimeError("Install qemu-system-aarch64 before launching vibeOS")
    if platform.system() != "Darwin":
        return str(installed)
    # Give the existing QEMU binary a normal Mac app identity. No client or
    # hypervisor code is compiled; the guest remains the same native vibeOS.
    bundle = ROOT / "target/grok-native/vm/vibeOS.app"
    binary = bundle / "Contents/MacOS/qemu-system-aarch64"
    source_digest = hashlib.sha256(installed.read_bytes()).hexdigest()
    marker = bundle.parent / "qemu-source.sha256"
    if not binary.is_file() or not marker.exists() or marker.read_text() != source_digest:
        binary.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(installed, binary)
        (bundle / "Contents/Info.plist").write_bytes(plistlib.dumps({
            "CFBundleExecutable": "qemu-system-aarch64",
            "CFBundleIdentifier": "com.subtractos.vibeos.qemu",
            "CFBundleName": "vibeOS",
            "CFBundleDisplayName": "vibeOS",
            "CFBundlePackageType": "APPL",
            "NSHighResolutionCapable": True,
        }))
        entitlements = bundle.parent / "qemu-entitlements.plist"
        entitlements.write_bytes(plistlib.dumps({"com.apple.security.hypervisor": True}))
        subprocess.run(["codesign", "--force", "--sign", "-", "--entitlements", str(entitlements), str(bundle)],
                       check=True, capture_output=True)
        marker.write_text(source_digest)
    return str(binary)


def valid_login_url(value):
    if not isinstance(value, str) or len(value) > 4096 or value != value.strip() or any(ord(c) < 32 for c in value):
        return False
    try:
        url = urlsplit(value)
        pairs = parse_qsl(url.query, strict_parsing=True)
        query = dict(pairs)
        return (url.scheme == "https" and url.netloc == "cursor.com"
                and url.path == "/loginDeepControl" and not url.fragment
                and len(pairs) == len(query)
                and set(query) <= {"challenge", "uuid", "mode", "redirectTarget", "supportsSelectedTeamLogin"}
                and query.get("mode") == "login" and query.get("redirectTarget") == "sand"
                and re.fullmatch(r"[A-Za-z0-9_-]{43}", query.get("challenge", "")) is not None
                and re.fullmatch(r"[a-fA-F0-9-]{36}", query.get("uuid", "")) is not None)
    except (ValueError, UnicodeError):
        return False


def valid_browser_url(value):
    return valid_login_url(value) or value in (
        "https://cursor.com/dashboard?tab=billing",
        "https://cursor.com/dashboard/spending",
    )


def browser_request_key(value, request_id):
    if type(request_id) is int and 0 < request_id <= (1 << 64) - 1:
        return (request_id, value)
    return (None, value)


def running(pid, disk):
    result = subprocess.run(["ps", "-p", str(pid), "-o", "command="], capture_output=True, text=True)
    return result.returncode == 0 and "qemu-system-aarch64" in result.stdout and str(disk) in result.stdout


def relay(pid, disk, port):
    opened = []
    while running(pid, disk):
        try:
            with urlopen(f"http://127.0.0.1:{port}/auth-url", timeout=2) as response:
                reply = json.loads(response.read(8192))
                value = reply.get("url")
            if valid_browser_url(value):
                key = browser_request_key(value, reply.get("requestId"))
                if key not in opened:
                    command = ["open", value] if platform.system() == "Darwin" else ["xdg-open", value]
                    subprocess.run(command, check=True, timeout=10, capture_output=True)
                    if len(opened) == 32:
                        opened.pop(0)
                    opened.append(key)
        except (OSError, ValueError, subprocess.SubprocessError):
            pass
        time.sleep(1)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--memory", type=int, default=256)
    parser.add_argument("--control-port", type=int, default=61041)
    parser.add_argument("--disk", type=Path, default=DISK)
    parser.add_argument("--detach", action="store_true")
    parser.add_argument("--tcg", action="store_true")
    parser.add_argument("--appperf", action="store_true", help="Log native paint and input latency")
    parser.add_argument("--no-auth-relay", action="store_true")
    parser.add_argument("--relay-only", type=int, help=argparse.SUPPRESS)
    args = parser.parse_args()
    disk = args.disk.resolve()
    if args.relay_only:
        relay(args.relay_only, disk, args.control_port)
        return
    if not 64 <= args.memory <= 4096 or not 1024 <= args.control_port <= 65535:
        parser.error("Use 64–4096 MiB RAM and a valid unprivileged control port")
    manifest = json.loads((RUNTIME / "manifest.json").read_text())
    for name, key in (("kernel.bin", "kernel"), ("system.img", "system")):
        if hashlib.sha256((RUNTIME / name).read_bytes()).hexdigest() != manifest[key]["sha256"]:
            raise RuntimeError(f"Retained {name} failed hash verification")
    SESSION.mkdir(parents=True, exist_ok=True, mode=0o700)
    SESSION.chmod(0o700)
    receipt = SESSION / "session.json"
    if receipt.exists():
        previous = json.loads(receipt.read_text())
        if running(previous["qemu_pid"], disk):
            print(f"The vibeOS desktop is already running (PID {previous['qemu_pid']}).")
            return
    with socket.socket() as check:
        # The previous guest may have closed with HTTP connections in TIME_WAIT.
        check.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        check.bind(("127.0.0.1", args.control_port))
    disk.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    if not disk.exists():
        with disk.open("xb") as file:
            file.truncate(16 * 1024 * 1024)
        disk.chmod(0o600)
    accelerated = not args.tcg and platform.system() == "Darwin" and platform.machine() == "arm64"
    display = "cocoa,zoom-to-fit=on,zoom-interpolation=on" if platform.system() == "Darwin" else "default"
    command = [qemu_executable(), "-name", "vibeOS", "-machine", "virt,gic-version=3",
               "-accel", "hvf" if accelerated else "tcg", "-cpu", "host" if accelerated else "cortex-a72",
               "-smp", "1", "-m", f"{args.memory}M", "-nodefaults", "-no-reboot",
               "-display", display, "-serial", f"file:{SESSION / 'guest.log'}", "-monitor", "none",
               "-kernel", str(RUNTIME / "kernel.bin"), "-initrd", str(RUNTIME / "system.img"),
               "-append", "hosttz=-480 res=2560x1600 scale=200" + (" appperf" if args.appperf else ""), "-global", "virtio-mmio.force-legacy=false",
               "-device", "virtio-gpu-device,xres=2560,yres=1600", "-device", "virtio-keyboard-device",
               "-device", "virtio-tablet-device", "-device", "virtio-rng-device",
               "-netdev", f"user,id=n0,hostfwd=tcp:127.0.0.1:{args.control_port}-:4827",
               "-device", "virtio-net-device,netdev=n0", "-drive", f"if=none,id=hd0,format=raw,file={disk}",
               "-device", "virtio-blk-device,drive=hd0"]
    environment = {name: value for name, value in os.environ.items()
                   if name not in {"ANTHROPIC_API_KEY", "DEEPSEEK_API_KEY", "XAI_API_KEY"}}
    with (SESSION / "qemu.log").open("ab") as log:
        vm = subprocess.Popen(command, cwd=ROOT, stdin=subprocess.DEVNULL,
                              stdout=log, stderr=subprocess.STDOUT, env=environment, start_new_session=True)
    time.sleep(.5)
    if vm.poll() is not None:
        raise RuntimeError("QEMU exited; inspect target/grok-native/desktop-session/qemu.log")
    helper = None
    if not args.no_auth_relay:
        with (SESSION / "auth-relay.log").open("ab") as log:
            helper = subprocess.Popen([sys.executable, str(Path(__file__).resolve()), "--relay-only", str(vm.pid),
                                       "--disk", str(disk), "--control-port", str(args.control_port)],
                                      cwd=ROOT, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT,
                                      start_new_session=True)
    receipt.write_text(json.dumps({"qemu_pid": vm.pid, "auth_relay_pid": helper.pid if helper else None,
        "memory_mib": args.memory, "disk": str(disk), "control_port": args.control_port,
        "display": "full native vibeOS desktop in QEMU", "command": command}, indent=2) + "\n")
    receipt.chmod(0o600)
    print(f"Opened the vibeOS desktop in QEMU (PID {vm.pid}, {args.memory} MiB assigned).")
    if not args.detach:
        try:
            vm.wait()
        except KeyboardInterrupt:
            vm.terminate()
            vm.wait(timeout=5)
        finally:
            if helper is not None and helper.poll() is None:
                helper.terminate()


if __name__ == "__main__":
    main()
