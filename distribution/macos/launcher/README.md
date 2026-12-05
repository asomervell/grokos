# Native macOS launcher

`main.m` launches the bundled arm64 QEMU runtime, boots the full GrokOS desktop,
and opens Grok. The installed app needs no Python, Homebrew, or separate VM setup.
The supported host floor is macOS 13 on Apple Silicon.

`grok-bot.icns` is the unmodified original Grok Bot macOS icon. Packaging copies
it directly, preserving every included resolution. The icon remains a third-party
brand asset; see `assets/brand/NOTICE.md` for provenance and rights.

Build on a Mac with the Command Line Tools:

```sh
python3 distribution/macos/package.py \
  --runtime /path/to/qemu-system-aarch64 \
  --guest /path/to/verified-desktop-images \
  --licenses /path/to/complete-license-notices \
  --output target/grokos-dist \
  --identity 'Developer ID Application: …' --dmg
```

The guest directory must contain `kernel.bin`, `system.img`, and the matching
build `manifest.json`. The packager verifies hashes, copies only these immutable
boot files, includes the runtime's non-system library dependencies, checks the
macOS deployment target, rejects private build paths, and signs inside out.
It measures LZMA, zlib, and LZFSE disk images and retains the smallest verified,
mountable result. `release.json` records exact sizes, format, and SHA-256.
Notarize and staple the signed DMG before publishing it.

At first launch the app creates a private sparse 16 MiB workspace under
`~/Library/Application Support/GrokOS`. Existing user data is never packaged.
One owned QEMU process runs per account; quitting it also stops the launcher.
Browser sign-in uses the guest's loopback relay and a strict HTTPS URL allowlist.
