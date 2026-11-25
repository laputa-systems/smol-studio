# Build the Apple Silicon app

In GitHub, open **Actions → Build Apple Silicon preview → Run workflow**. Download the app ZIP and its SHA-256 checksum from the new preview under **Releases**. Anyone with read access to the private repo can download it. These builds use an ad hoc signature. On a personal Mac, testers who trust the build can use **System Settings → Privacy & Security → Open Anyway** after the first launch attempt.

Pushing a version tag matching Cargo.toml, such as `v1.0.0`, also attaches the ZIP and checksum to a draft prerelease. The workflow downloads the pinned CLI and engine from the private [runtime inputs release](https://github.com/smol-machines/smol-studio/releases/tag/runtime-darwin-arm64-cfs-refill-1) and verifies their [checksums](macos-arm64-inputs.sha256).

## Build locally with the release inputs

From a Studio checkout on Apple Silicon, use Rust 1.95+, Xcode Command Line Tools, GitHub CLI, and Python 3.11+.

```sh
studio="$PWD"
work=$(mktemp -d)
cd "$work"
gh release download runtime-darwin-arm64-cfs-refill-1 -R smol-machines/smol-studio -p '*.tar.gz'
inputs="$studio/packaging/macos-arm64-inputs.sha256"
shasum -a 256 -c "$inputs"
python3 "$studio/packaging/package.py" --cli-archive smol-1.36.1-darwin-arm64.tar.gz --cli-checksums "$inputs" \
  --runtime-archive smolvm-1.36.1-darwin-arm64.tar.gz --checksums "$inputs" --output dist
```

## Rebuild the guest firmware

The Apple Silicon package uses smolvm `a0b78c4f` and Linux 6.18.60. Studio patches the guest scheduler to renew an expired container CPU budget on the active vCPU. [Scheduler patch](linux-cfs-refill.patch) · [Benchmark](../benchmarks/resources/http/hash/refill/README.md)

On Linux with LLVM, Clang, LLD, the kernel build dependencies, and GNU Make, start with a clean libkrunfw checkout. The firmware Makefile verifies the kernel tarball and applies its existing patches before the Studio patch.

```sh
studio="$PWD"
git clone https://github.com/smol-machines/libkrunfw.git firmware
cd firmware
git checkout --detach f785fd68d945280d63b498dde89d00229d214ed3
make ARCH=arm64 GUESTARCH=aarch64 LLVM=1 linux-6.18.60
patch -d linux-6.18.60 -p1 < "$studio/packaging/linux-cfs-refill.patch"
make -C linux-6.18.60 ARCH=arm64 LLVM=1 -j8 Image
python3 bin2cbundle.py --os Darwin -t Image linux-6.18.60/arch/arm64/boot/Image kernel.c
```

Copy `kernel.c` to an Apple Silicon Mac with Xcode Command Line Tools. Embed and sign the guest kernel.

```sh
clang -w -mmacosx-version-min=11.0 -O2 -dynamiclib -Wl,-install_name,libkrunfw.5.dylib \
  -DABI_VERSION=5 kernel.c -o libkrunfw.5.dylib
codesign -f -s - libkrunfw.5.dylib
```

Copy the signed library back to Linux. Replace the firmware in both original archives using bsdtar. The script checks the input digests and updates the engine's internal checksum file. Compiler versions, paths and build timestamps can change the resulting digest.

```sh
gh release download runtime-darwin-arm64-a0b78c4f -R smol-machines/smol-studio -p '*.tar.gz' -D original
bash "$studio/packaging/replace-macos-firmware.sh" original libkrunfw.5.dylib updated
```

## Rebuild the original CLI

The original Studio 1.0.0 preview used the ARM64 distribution from smolvm commit `a0b78c4f` and a patched Smol CLI. Both archives report version 1.36.1. The checksum below identifies the engine used in the benchmarks. [Engine build](https://github.com/smol-machines/smolvm/actions/runs/45144411958) · [CLI patch](smol-cli-owned-boot.patch)

```sh
studio="$PWD"
work=$(mktemp -d)
gh run download 45144411958 -R smol-machines/smolvm -n dist-darwin-arm64 -D "$work"
engine=smolvm-1.36.1-darwin-arm64.tar.gz
cd "$work"
echo "122c1560e8c63d9403b9f1b1e42acbc656e8a1cc574a0566420aaa38cd5f88f7  $engine" > engine.sha256
shasum -a 256 -c engine.sha256

git clone https://github.com/smol-machines/smolvm.git engine-source
git -C engine-source checkout --detach a0b78c4f0015cac33d7731fe482ede3e5dfecb28
git clone https://github.com/smol-machines/smol.git engine-source/sdk
cd engine-source/sdk
git checkout --detach ddfaac3ef67442b2f37e1214f91fa5d4206fb990
git apply "$studio/packaging/smol-cli-owned-boot.patch"
COPYFILE_DISABLE=1 ENGINE_TARBALL="$work/$engine" OUT_DIR="$work" bash scripts/build-smol-dist.sh darwin-arm64

cd "$work"
cli=smol-1.36.1-darwin-arm64.tar.gz
shasum -a 256 "$cli" > cli.sha256
python3 "$studio/packaging/package.py" --cli-archive "$cli" --cli-checksums cli.sha256 \
  --runtime-archive "$engine" --checksums engine.sha256 --output "$work/dist"
cd dist
ditto -x -k smol-studio-1.0.0-darwin-arm64.zip .
open "smol-studio-1.0.0-darwin-arm64/Smol Studio.app"
```
