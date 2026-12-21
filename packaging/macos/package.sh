#!/bin/sh
set -eu

if [ "$(uname -s)" != Darwin ]; then
    echo "Build the application bundle on macOS." >&2
    exit 1
fi

cd "$(dirname "$0")/../.."
export CARGO_TARGET_DIR="$PWD/target"
export MACOSX_DEPLOYMENT_TARGET=12.0
plutil -lint packaging/macos/Info.plist
cargo +1.100.1 build --release --frozen

# Keep existing local bundles intact and sign only the freshly built copy.
bundle=$(mktemp -d "$CARGO_TARGET_DIR/macos.XXXXXX")
app="$bundle/WebcamBarcode.app"
mkdir -p "$app/Contents/MacOS"
cp packaging/macos/Info.plist "$app/Contents/Info.plist"
cp "$CARGO_TARGET_DIR/release/webcam-barcode" "$app/Contents/MacOS/"
codesign --force --sign - "$app"
codesign --verify --strict "$app"
printf 'Built %s\n' "$app"
