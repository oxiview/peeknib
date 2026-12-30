#!/bin/bash
# Double-click in Finder or run from any working directory.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd -P)"
cd "$root"
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"

if [[ "$(uname -s)" != Darwin ]]; then
    echo 'This packaging script requires macOS.' >&2
    exit 1
fi
for tool in cargo xcrun codesign hdiutil plutil; do
    if ! command -v "$tool" >/dev/null; then
        echo "Missing $tool. Install rustup and Xcode Command Line Tools first." >&2
        exit 1
    fi
done

target=aarch64-apple-darwin
echo "Building PeekNib for $target..."
cargo build --locked --release --target "$target" --target-dir "$root/target" \
    --package peeknib --bin peeknib
binary="$root/target/$target/release/peeknib"
archs="$(xcrun lipo -archs "$binary")"
if [[ "$archs" != arm64 ]]; then
    echo "Expected only arm64, found $archs." >&2
    exit 1
fi

# Cargo omits the package name from the ID when it matches the directory.
pkgid="$(cargo pkgid --locked --package peeknib)"
version="${pkgid##*#}"
version="${version##*@}"
numeric="${version%%[-+]*}"
min_os="$(xcrun otool -l "$binary" | awk '$1 == "minos" { print $2 }')"
if [[ ! "$numeric" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ || -z "$min_os" ]]; then
    echo 'Could not determine the bundle version or macOS deployment target.' >&2
    exit 1
fi

mkdir -p "$HOME/.tmp" "$root/dist"
work="$(mktemp -d "$HOME/.tmp/peeknib-dmg.XXXXXXXX")"
trap 'rm -rf "$work"' EXIT
stage="$work/volume"
app="$stage/PeekNib.app"
plist="$app/Contents/Info.plist"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m 755 "$binary" "$app/Contents/MacOS/peeknib"
install -m 644 assets/PeekNib.icns "$app/Contents/Resources/PeekNib.icns"
install -m 644 packaging/macos/Info.plist "$plist"
plutil -insert CFBundleShortVersionString -string "$numeric" "$plist"
plutil -insert CFBundleVersion -string "$numeric" "$plist"
plutil -insert LSMinimumSystemVersion -string "$min_os" "$plist"
plutil -lint "$plist"

# Local ad hoc signing works without access to a developer account or keychain.
codesign --force --sign - --timestamp=none "$app"
codesign --verify --strict --verbose=2 "$app"
ln -s /Applications "$stage/Applications"

name="PeekNib-$version-arm64.dmg"
echo "Creating $name..."
hdiutil create -quiet -volname PeekNib -fs HFS+ -format UDZO -srcfolder "$stage" "$work/$name"
hdiutil verify -quiet "$work/$name"
mv -f "$work/$name" "$root/dist/$name"
printf '\nReady: %s/dist/%s\n' "$root" "$name"
