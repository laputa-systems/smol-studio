#!/usr/bin/env bash
# Rebuild both pinned Darwin archives on Linux, keeping file modes, hard links and symlinks.
set -euo pipefail
umask 022
inputs=$(realpath "${1:?Usage: replace-macos-firmware.sh ORIGINAL_ARCHIVE_DIR FIRMWARE NEW_DIR}")
firmware=$(realpath "${2:?Supply the rebuilt libkrunfw.5.dylib}")
out=${3:?Supply a new output directory}
if [[ -e $out || -L $out ]]; then echo "Output path already exists: $out" >&2; exit 1; fi
work=$(mktemp -d "$(dirname "$out")/.studio-firmware.XXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir "$work/archives"
old=cc001d18bf4472313d9563e19f76f331a0adfb136d107e2b98eecd1514997e26
new=$(sha256sum "$firmware" | cut -d' ' -f1)
for tool in smol smolvm; do
    root=$tool-1.36.1-darwin-arm64
    archive=$root.tar.gz
    case $tool in
        smol) original=e91b8f6229ff6f3e937f607b105261a0d80895bf7450a560a3871020ed235232 ;;
        smolvm) original=122c1560e8c63d9403b9f1b1e42acbc656e8a1cc574a0566420aaa38cd5f88f7 ;;
    esac
    (cd "$inputs" && echo "$original  $archive" | sha256sum -c -)
    lib=$root/lib/libkrunfw.5.dylib
    files=("$lib")
    exclude=(--exclude "$lib")
    mkdir -p "$work/$root/lib"
    test "$(bsdtar -xOf "$inputs/$archive" "$lib" | sha256sum | cut -d' ' -f1)" = "$old"
    install -m755 "$firmware" "$work/$lib"
    if [[ $tool == smolvm ]]; then
        manifest=$root/checksums.txt
        bsdtar -xOf "$inputs/$archive" "$manifest" |
            sed "s|^$old  lib/libkrunfw|$new  lib/libkrunfw|" > "$work/$manifest"
        test "$(grep -c "^$new  lib/libkrunfw" "$work/$manifest")" = 2
        files+=("$manifest")
        exclude+=(--exclude "$manifest")
    fi
    # Copy existing entries at the archive level to preserve guest ownership and links.
    bsdtar -cf "$work/base.tar" "${exclude[@]}" "@$inputs/$archive"
    owner=(--uid 0 --gid 0 --uname root --gname root)
    if [[ $tool == smol ]]; then owner=(--uid 501 --gid 20 --uname binsquare --gname staff); fi
    (cd "$work" && touch -d @0 "${files[@]}")
    bsdtar -rf "$work/base.tar" "${owner[@]}" -C "$work" "${files[@]}"
    gzip -n -c "$work/base.tar" > "$work/archives/$archive"
done
mv -Tn "$work/archives" "$out"
test ! -e "$work/archives"
(cd "$out" && sha256sum *.tar.gz)
