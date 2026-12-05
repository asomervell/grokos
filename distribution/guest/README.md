# Compact full guest

Rebuild every executable in an existing full desktop image with Rust's
size-focused release profile. The kernel and every desktop asset are retained;
the image must contain the same files after rebuilding. Native Grok is rebuilt
from its current source, including authentication and UI changes.

From the repository root:

```sh
python3 distribution/guest/build-small.py \
  --base target/grok-native/desktop \
  --output target/grokos-guest-size/s \
  --opt s --jobs 3
```

The base directory needs `kernel.bin` and `system.img`. The existing Rust
toolchain and `aarch64-unknown-none` target are required. Build caches are shared
between comparisons in `target/grokos-guest-size/build`; `--target-dir` can select
another cache. Run again with `--opt z` and a different output directory to
compare more aggressive size optimization. Boot and exercise the selected
candidate before packaging it: smaller machine code does not prove unchanged
performance.

Each output contains the full `kernel.bin`, `system.img`, and `manifest.json`
with raw size, deterministic gzip size, and SHA-256 for each file. The script
verifies the image round trip, unchanged asset bytes and file names, and absence
of personal build paths. Repository and Cargo registry paths are remapped in
both builds. No credentials, session state, or host filesystem data are added.
The output is an input to the macOS app packager, not an installer itself.
