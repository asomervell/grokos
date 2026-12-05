# Building the Mac download

Build on Apple Silicon with Xcode Command Line Tools, the pinned Rust toolchain,
Python 3.11+, CMake, and pkg-config. End users need none of these build tools.

```sh
cargo xtask build --release
python3 experiments/grok-native/desktop.py --skip-normal-build
python3 distribution/guest/build-small.py \
  --base target/grok-native/desktop --output target/grokos-guest-size/z --opt z
bash distribution/macos/runtime/build.sh
python3 distribution/macos/collect_licenses.py \
  --source . --runtime target/grokos-runtime/licenses \
  --output target/grokos-release-licenses
python3 distribution/macos/package.py \
  --runtime target/grokos-runtime/build/qemu-system-aarch64 \
  --guest target/grokos-guest-size/z \
  --licenses target/grokos-release-licenses \
  --output target/grokos-dist \
  --identity 'Developer ID Application: YOUR ORGANIZATION (TEAMID)' --dmg
```

The guest optimizer preserves the complete desktop file set. The runtime build
keeps native Cocoa display, hardware virtualization, networking, and the guest's
devices. The packager rejects host paths and unsupported deployment targets,
signs nested executables, compares three DMG compression formats, and checks the
mounted result. `release.json` records sizes and checksums.

Only the immutable kernel and system image enter the app. Its writable disk is
created in the user's Application Support directory on first launch. Never copy
a development workspace, credentials, logs, or screenshots of real accounts
into a release.

Publish the exact `grokos-runtime-sources.tar` with each binary release, alongside
the source revision and checksums. The archive includes QEMU, statically linked
dependency sources, build instructions, and patches.

Before general distribution, notarize and staple the signed DMG using the
release owner's existing `notarytool` credentials, then verify the stapled
artifact. A Developer ID signature alone is not Apple notarization. Label
unnotarized previews explicitly.
