# Third-party notices

GrokOS original additions are licensed under Apache-2.0 ([LICENSE](LICENSE)). Copyright 2026 GrokOS contributors.

The included vibeOS kernel, bootloader, libraries, desktop applications, and build tools remain MIT-licensed. Copyright (c) 2026 DimitriFourny. The complete notice is in [LICENSES/vibeOS-MIT.txt](LICENSES/vibeOS-MIT.txt); provenance and update instructions are in [UPSTREAM.md](UPSTREAM.md).

Bundled font files remain under SIL Open Font License 1.1. Lato is copyright Łukasz Dziedzic; Source Code Pro is copyright Adobe. Their complete notices are in `assets/fonts/OFL-Lato.txt` and `assets/fonts/OFL-SourceCodePro.txt`.

Cryptography and TLS tests include public standards and third-party test vectors. Their provenance, original copyright notices, redistribution terms, and checksums remain in `libs/crypto/tests/vectors/README.md`, the adjacent license files, and `libs/tls/tests/data/README.md`. Public example keys in these test vectors are deliberately non-secret test inputs.

Rust dependencies are identified by the checked-in Cargo lockfiles and retain their respective licenses. They are fetched from their package registries when building; they are not relicensed by this project.

The macOS distribution includes a separate QEMU executable, licensed under GPL-2.0-or-later, and its runtime dependencies. Their licenses, source provenance, and reproducible build instructions must accompany each binary release in the app's `Contents/Resources/licenses` directory. QEMU and its dependencies are not covered by the GrokOS Apache license.

The original Grok Bot icon remains third-party brand artwork, excluded from the code licenses. See `assets/brand/NOTICE.md` for provenance and attribution.
