#!/bin/bash
# Report macOS bundle versions and allocated KiB. du counts hard links once per app.
set -euo pipefail
export LC_ALL=C
(( $# > 0 )) || { echo 'Usage: measure.sh APP_BUNDLE [...]' >&2; exit 2; }
printf 'bundle\tversion\tallocated_KiB\n'
for app in "$@"; do
    version=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Contents/Info.plist")
    kib=$(du -sk "$app" | awk '{print $1}')
    printf '%s\t%s\t%s\n' "$(basename "$app")" "$version" "$kib"
done
