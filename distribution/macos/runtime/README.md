# Bundled Mac runtime

This builds the native Cocoa QEMU display and hardware-accelerated ARM virtual
machine used by GrokOS. It includes the `virt` machine, virtio GPU, keyboard,
tablet, network, block storage and entropy devices. No firmware is needed: the
launcher loads the kernel and complete system image directly. QEMU is a separate
GPL-2.0-or-later executable, not part of the Apache-licensed GrokOS additions.

`build.sh` requires Apple Silicon, Xcode Command Line Tools, Python 3.12+, CMake,
pkg-config and a network connection. Build products stay in
`target/grokos-runtime` in the repository, or beside `runtime/` in an unpacked
source archive. `$GROKOS_RUNTIME_BUILD` overrides either default. Dependencies are built from
the pinned source archives in `dependencies.json`, with macOS 13 as the deployment
target. QEMU 11.1.4 is pinned by SHA-256. All non-system libraries are static.

The minimal configuration removes TCG, other machine models, remote displays,
audio, tools, firmware, plugins and optional host storage/TLS libraries. Guest
networking still uses libslirp. `cocoa-title.patch` changes the host window
title. `cocoa-retina.patch` opens the guest at its natural backing-pixel size,
fitting smaller displays without overriding later manual window sizing. QEMU
attribution and licenses remain in the distribution.

Ship the `licenses/` output with the app and publish the corresponding
`grokos-runtime-sources.tar` alongside every binary release. It includes all
source archives, checksums, this build recipe and patches, allowing users to
rebuild QEMU and relink it with modified LGPL GLib. Apple system frameworks are
provided by macOS. Do not replace this source artifact with source links alone.

To rebuild from the release source archive:

```sh
mkdir grokos-runtime-source
tar -xf grokos-runtime-sources.tar -C grokos-runtime-source
cd grokos-runtime-source
./runtime/build.sh
```

Set `PYTHON` to a Python 3.12+ executable if `python3` is older. The unpacked
archives are reused; build outputs and licenses remain inside this directory.
