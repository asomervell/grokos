# GrokOS

A full Rust operating system with a native Grok desktop, based on [vibeOS](https://github.com/DimitriFourny/vibeOS). Stone and Paper themes, live conversations, and account switching.

![Native GrokOS desktop with fictional demo conversations](docs/screenshots/grokos-stone.jpg)

[Paper](docs/screenshots/grokos-paper.jpg) · [Activity](docs/screenshots/grokos-activity.jpg)

## Install

Download the macOS DMG from [Releases](https://github.com/asomervell/grokos/releases), open it, and drag **GrokOS** into **Applications**. Open GrokOS and sign in through your browser.

Requires an **Apple Silicon Mac running macOS 13 or later**. The app includes its VM runtime; no Homebrew, Python, or separate VM installation is needed.

## Inside

- **Rust kernel:** memory management, scheduling, drivers, networking, and filesystems.
- **Rust OS and desktop:** system services, compositor, native controls, applications, and Grok.
- **Mac host:** a small native launcher and bundled QEMU runtime using Apple's hardware virtualization.

The VM is allocated **128 MiB RAM**; the host runtime uses additional memory. A private **16 MiB writable disk** is created on first launch. No account or session is included in the download.

## Build

Install the pinned Rust toolchain, then run:

```sh
cargo xtask build --release
python3 experiments/grok-native/desktop.py --skip-normal-build
```

Packaging tools live in [`distribution/`](distribution/).

GrokOS additions use **Apache-2.0**. vibeOS retains **MIT**; QEMU and other dependencies retain their own licenses. See [notices](THIRD_PARTY_NOTICES.md) and [upstream updates](UPSTREAM.md).
