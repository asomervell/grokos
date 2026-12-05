# vibeOS upstream

GrokOS is based on [vibeOS](https://github.com/DimitriFourny/vibeOS), by DimitriFourny. The starting upstream revision is `95012b38d239eb24bb902412b7308bf8873d0edc`. The kernel, drivers, libraries, desktop, applications, bootloader, and build tools retain their upstream MIT license; see [LICENSES/vibeOS-MIT.txt](LICENSES/vibeOS-MIT.txt).

This repository starts with a fresh Git history. GrokOS additions are Apache-2.0; importing the upstream source does not replace its license or notices.

To review an upstream update without importing its history into GrokOS:

1. Clone the upstream repository into a separate working directory.
2. In that checkout, create a patch with `git diff --binary 95012b38d239eb24bb902412b7308bf8873d0edc <new-revision> -- .cargo assets boot kernel libs user xtask Cargo.toml Cargo.lock rust-toolchain.toml > upstream.patch`.
3. In a clean GrokOS branch, review the patch and run `git apply --check /path/to/upstream.patch`. If it applies cleanly, run `git apply /path/to/upstream.patch`. If GrokOS changes conflict, use `git apply --reject /path/to/upstream.patch`, resolve every `.rej` against the old and new files in the separate upstream checkout, and remove the resolved reject files. A fresh export has no upstream Git blobs, so do not rely on `git apply --3way`.
4. Build and test the native desktop, then record the new upstream revision here and commit the reviewed update normally. Do not merge unrelated upstream history into this repository.
