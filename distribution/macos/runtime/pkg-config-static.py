#!/usr/bin/env python3
"""Resolve package libraries to available static archives on macOS.

System libraries/frameworks remain dynamic. QEMU's --static asks the Darwin
linker for a fully static executable, which macOS does not support.
"""
import os
import shlex
import subprocess
import sys

args = sys.argv[1:]
link_query = any(flag in args for flag in ("--libs", "--libs-only-l"))
if any(flag.startswith("--libs") for flag in args) and "--static" not in args:
    args = ["--static", *args]
result = subprocess.run([os.environ.get("REAL_PKG_CONFIG", "pkg-config"), *args],
                        capture_output=True, text=True, check=False)
if result.returncode == 0 and link_query:
    tokens = shlex.split(result.stdout)
    paths = [token[2:] for token in tokens if token.startswith("-L")]
    paths += [path for path in os.environ.get("GROKOS_STATIC_LIB_PATH", "").split(os.pathsep) if path]
    resolved = []
    for token in tokens:
        if token.startswith("-l"):
            token = next((os.path.join(path, "lib" + token[2:] + ".a")
                          for path in paths
                          if os.path.isfile(os.path.join(path, "lib" + token[2:] + ".a"))), token)
        resolved.append(token)
    sys.stdout.write(" ".join(shlex.quote(token) for token in resolved) + "\n")
else:
    sys.stdout.write(result.stdout)
sys.stderr.write(result.stderr)
sys.exit(result.returncode)
