#!/usr/bin/env bash
# Build a universal (x86_64 + arm64) macOS application bundle in dist/Rondone.app.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

VERSION="$(sed -nE 's/^version = "([^"]+)".*/\1/p' Cargo.toml | head -1)"
APP_NAME="Rondone"
DIST="$ROOT/dist"
APP="$DIST/$APP_NAME.app"

rustup target add x86_64-apple-darwin aarch64-apple-darwin >/dev/null
cargo build --release --target x86_64-apple-darwin
cargo build --release --target aarch64-apple-darwin

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

lipo -create \
  "target/x86_64-apple-darwin/release/rondone" \
  "target/aarch64-apple-darwin/release/rondone" \
  -output "$APP/Contents/MacOS/rondone"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleDisplayName</key><string>Rondone</string>
  <key>CFBundleExecutable</key><string>rondone</string>
  <key>CFBundleIdentifier</key><string>dev.rondone.app</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleName</key><string>Rondone</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleVersion</key><string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSPrincipalClass</key><string>NSApplication</string>
</dict>
</plist>
PLIST

# Ad-hoc signature so the bundle can be launched locally without a developer id.
codesign --force --deep --sign - "$APP" >/dev/null 2>&1 || true

echo "Built $APP"
lipo -info "$APP/Contents/MacOS/rondone"
