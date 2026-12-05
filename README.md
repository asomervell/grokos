# GrokOS

GrokOS is a complete Rust operating system with its own kernel, native desktop, and Grok application in one 6MB download.

Inspired by the 70KB program required to land on the moon. Although this includes a VM and a GUI. No javascript was harmed (or used) in the making of this stack.

![Native GrokOS desktop with fictional demo conversations](docs/screenshots/grokos-cover.png)

Stone and Paper themes, live conversations, and account switching.

## Install

Download macOS DMG from [Releases](https://github.com/asomervell/grokos/releases), open it, drag GrokOS into Applications. Open GrokOS and sign in through your browser. The current packaged release requires macOS 13+ on Apple Silicon and includes the VM runtime. The ARM64 guest targets QEMU’s virtual hardware; physical ARM PCs and Raspberry Pi are not yet validated.

## Inside

- **Rust kernel:** memory management, scheduling, drivers, networking, and filesystems.
- **Rust OS and desktop:** system services, compositor, native controls, applications, and Grok.
- **Mac host:** a small native launcher and bundled QEMU runtime using Apple's hardware virtualization.

The desktop defaults to 2560×1600 at 200% scale. The VM is allocated 256 MiB RAM; the host runtime uses additional memory. A private 16 MiB writable disk is created on first launch. No account or session is included in the download.

## Build

Install the pinned Rust toolchain, then run:

```sh
cargo xtask build --release
python3 experiments/grok-native/desktop.py --skip-normal-build
```

Packaging tools live in [`distribution/`](distribution/).

## License

GrokOS is Apache-2.0 licensed. Based on [vibeOS](https://github.com/DimitriFourny/vibeOS) (MIT); QEMU and other dependencies retain their own licenses. See [notices](THIRD_PARTY_NOTICES.md) and [upstream updates](UPSTREAM.md).

Independent developer proof of concept. This project explores a native operating system and desktop experience for use with Grok. It is not affiliated with, sponsored by, or endorsed by SpaceX Super Intelligence LLC or its affiliates. Grok and associated trademarks, logos, and brand assets belong to their respective owners. No ownership of, or rights to, those marks are claimed or granted.
