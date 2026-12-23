#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
mode=release
universal=false
for option in "$@"; do
  case "$option" in
    --preview) mode=debug ;;
    --universal) universal=true ;;
    *) echo "Usage: $0 [--preview] [--universal]" >&2; exit 2 ;;
  esac
done
if [ "$mode" = debug ]; then
  cargo build --locked --bin agent-one
else
  cargo build --locked --release --bin agent-one
fi
root="${CARGO_TARGET_DIR:-target}"
target="$root/$mode"
app="$target/Agent One.app"
mkdir -p "$app/Contents/MacOS"
if [ "$universal" = true ]; then
  case "$(uname -m)" in
    x86_64) other=aarch64-apple-darwin ;;
    arm64) other=x86_64-apple-darwin ;;
    *) echo "Unsupported host" >&2; exit 1 ;;
  esac
  if [ "$mode" = debug ]; then
    cargo build --locked --target "$other" --bin agent-one
  else
    cargo build --locked --release --target "$other" --bin agent-one
  fi
  lipo -create "$target/agent-one" "$root/$other/$mode/agent-one" -output "$app/Contents/MacOS/agent-one"
else
  cp "$target/agent-one" "$app/Contents/MacOS/agent-one"
fi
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
