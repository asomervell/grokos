#!/usr/bin/env python3
"""Check the bundled runtime and boot a clean guest without touching user state."""
import argparse
import json
from pathlib import Path
import re
import subprocess
import tempfile

parser = argparse.ArgumentParser()
parser.add_argument("runtime", type=Path)
parser.add_argument("guest", type=Path)
parser.add_argument("--output", type=Path, required=True)
args = parser.parse_args()
runtime = args.runtime.resolve()
guest = args.guest.resolve()
data = runtime.read_bytes()
for forbidden in (b"/Users/", b"/var/folders/"):
    if forbidden in data:
        raise SystemExit("Private build path remains in runtime: " + forbidden.decode())
deps = subprocess.check_output(["otool", "-L", str(runtime)], text=True)
for line in deps.splitlines()[1:]:
    path = line.strip().split(" (")[0]
    if not path.startswith(("/System/Library/", "/usr/lib/")):
        raise SystemExit("External runtime dependency: " + path)
load_commands = subprocess.check_output(["otool", "-l", str(runtime)], text=True)
minimum = re.search(r"minos (\S+)", load_commands).group(1)
if minimum != "13.0":
    raise SystemExit("Unexpected minimum macOS: " + minimum)
with tempfile.TemporaryDirectory(prefix="grokos-runtime-check-") as temporary:
    directory = Path(temporary)
    disk = directory / "userdata.img"
    with disk.open("wb") as file:
        file.truncate(16 * 1024 * 1024)
    command = [str(runtime), "-machine", "virt,gic-version=3", "-cpu", "host",
               "-accel", "hvf", "-smp", "1", "-m", "256M", "-nodefaults",
               "-no-reboot", "-display", "none", "-monitor", "none", "-serial", "stdio",
               "-global", "virtio-mmio.force-legacy=false",
               "-kernel", str(guest / "kernel.bin"), "-initrd", str(guest / "system.img"),
               "-append", "autostart=/bin/grok res=2560x1600 scale=200",
               "-device", "virtio-gpu-device,xres=2560,yres=1600",
               "-device", "virtio-keyboard-device", "-device", "virtio-tablet-device",
               "-device", "virtio-rng-device", "-netdev", "user,id=net0",
               "-device", "virtio-net-device,netdev=net0", "-drive",
               "if=none,id=userdata,format=raw,file=" + str(disk),
               "-device", "virtio-blk-device,drive=userdata"]
    process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    try:
        output, _ = process.communicate(timeout=8)
        raise SystemExit("Guest exited before verification: " + output.decode(errors="replace"))
    except subprocess.TimeoutExpired:
        process.terminate()
        output, _ = process.communicate(timeout=5)
    log = output.decode(errors="replace")
    checks = {"boot_complete": "boot complete" in log,
              "grok_started": bool(re.search(r"(?:started|launched) /bin/grok", log)) and "grok: window shown" in log,
              "gpu": "display: virtio-gpu 2560x1600" in log,
              "scale": bool(re.search(r"compositor: 2560x1600,.*scale 200 %", log)),
              "input": "Keyboard" in log and "Tablet" in log,
              "rng": "CSPRNG seeded from the entropy source" in log,
              "network": "eth0 configured by DHCP" in log,
              "block": "fs: mounted vibefs" in log,
              "no_panic": "PANIC" not in log and "panicked" not in log}
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.with_suffix(".log").write_text(log)
    args.output.write_text(json.dumps({"minimum_macos": minimum,
                                      "bytes": len(data), "checks": checks}, indent=2) + "\n")
    if not all(checks.values()):
        raise SystemExit("Guest checks failed: " + json.dumps(checks))
    print(args.output.read_text())
