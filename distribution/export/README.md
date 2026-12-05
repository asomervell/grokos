# Clean source export

Run `python3 distribution/export/export_source.py /path/to/new/grokos` from the development checkout. The destination must be empty on its first run; subsequent runs update only files owned by the ignored `target/source-export.json` receipt. README and release workflows can be added independently.

The allowlist includes tracked OS source, the native Grok guest, and source-only distribution tooling. It excludes Git history, development notes, other experiments, screenshots, runtime state, build outputs, and disk images. Upstream synthetic terminal identities are replaced with generic examples. MIT and third-party license notices stay intact.

Before publishing, rerun after all source changes and run `python3 distribution/export/export_source.py /path/to/grokos --audit-only`. Add `--private-marker <value>` for account-specific strings that must not appear; values are never printed or saved. The audit checks source, including added README/workflow files. It intentionally retains published cryptographic test vectors and public authorship/license notices. Review the allowlist and repository contents before initializing a fresh Git history.
