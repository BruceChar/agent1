#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
mode=release
if [ "${1:-}" = --preview ]; then
  mode=debug
  cargo build --locked --bin agent-one
else
  cargo build --locked --release --bin agent-one
fi
root="${CARGO_TARGET_DIR:-target}"
target="$root/$mode"
app="$target/Agent One.app"
mkdir -p "$app/Contents/MacOS"
cp "$target/agent-one" "$app/Contents/MacOS/agent-one"
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>dev.agent-one.desktop</string>
  <key>CFBundleName</key><string>Agent One</string>
  <key>CFBundleExecutable</key><string>agent-one</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.1.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign - "$app"
codesign --verify "$app"
printf '%s\n' "$app"

ditto -c -k --keepParent "$app" "$root/Agent-One-macOS.zip"
