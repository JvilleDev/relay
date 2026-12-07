#!/usr/bin/env bash
# Build dist/Relay.app and the zip that releases and updates use (Apple Silicon).
set -euo pipefail
cd "$(dirname "$0")/../.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
cargo build --release --locked -p relay-desktop -p relay-cli

app=dist/Relay.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp packaging/macos/relay.icns "$app/Contents/Resources/"
cp target/release/relay-desktop target/release/relay "$app/Contents/MacOS/"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Relay</string>
  <key>CFBundleIdentifier</key><string>dev.jville.relay</string>
  <key>CFBundleExecutable</key><string>relay-desktop</string>
  <key>CFBundleIconFile</key><string>relay</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSMicrophoneUsageDescription</key>
  <string>Relay uses the headset microphone for sidetone and the microphone test.</string>
</dict>
</plist>
PLIST
# Ad-hoc signature: no Apple developer account.
codesign --force --deep --sign - "$app"
ditto -c -k --keepParent "$app" dist/Relay-macos-arm64.zip
