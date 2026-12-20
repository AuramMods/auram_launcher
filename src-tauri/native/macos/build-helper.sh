#!/bin/sh
set -eu

source_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
output=$1
identity=${2:--}

if [ "$identity" = "-" ]; then
    timestamp=--timestamp=none
else
    timestamp=--timestamp
fi
for name in Auram AuramPlay; do
    destination="$output/$name.app"
    plist="$destination/Contents/Info.plist"
    mkdir -p "$destination/Contents/MacOS" "$destination/Contents/Resources"
    cp "$source_dir/Info.plist" "$plist"
    if [ "$name" = AuramPlay ]; then
        /usr/bin/plutil -replace CFBundleIdentifier -string art.arcane.auram.game.play "$plist"
        /usr/bin/plutil -insert LSApplicationCategoryType -string public.app-category.games "$plist"
        /usr/bin/plutil -replace LSSupportsGameMode -bool YES "$plist"
    fi
    cp "$source_dir/Auram.icns" "$destination/Contents/Resources/Auram.icns"
    cp "$source_dir/../../../assets/icon.png" "$destination/Contents/Resources/Auram.png"
    /usr/bin/xcrun clang -arch arm64 -mmacosx-version-min=12.0 -O2 -Wall -Wextra -Werror \
        -framework AppKit "$source_dir/launcher.m" -o "$destination/Contents/MacOS/Auram"
    /usr/bin/codesign --force --sign "$identity" "$timestamp" --options runtime \
        --entitlements "$source_dir/Entitlements.plist" "$destination"
done
