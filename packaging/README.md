# Build the Apple Silicon app

In GitHub, open **Actions → Build Apple Silicon preview → Run workflow**. Download the app ZIP and its SHA-256 checksum from the new preview under **Releases**. Anyone with read access to the private repo can download it. These builds use an ad hoc signature. On a personal Mac, testers who trust the build can use **System Settings → Privacy & Security → Open Anyway** after the first launch attempt.

Pushing a version tag matching Cargo.toml, such as `v1.0.0`, also attaches the ZIP and checksum to a draft prerelease. The workflow downloads the benchmarked CLI and engine from the private [runtime inputs release](https://github.com/smol-machines/smol-studio/releases/tag/runtime-darwin-arm64-a0b78c4f) and verifies their [checksums](macos-arm64-inputs.sha256).

## Rebuild from source

Run these commands from a Smol Studio checkout on an Apple Silicon Mac. Packaging uses Rust 1.95 or newer, Xcode Command Line Tools, Git, an authenticated GitHub CLI to fetch the engine artifact, and Python 3.11 or newer. The resulting app includes the CLI, engine, and Docker tools.

The benchmarked Studio 1.0.0 package used the ARM64 distribution from smolvm commit `a0b78c4f` and a patched Smol CLI. Both archives report version 1.36.1. The checksum below identifies the engine used in the benchmarks. [Engine build](https://github.com/smol-machines/smolvm/actions/runs/45144411958) · [CLI patch](smol-cli-owned-boot.patch)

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
