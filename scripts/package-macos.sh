#!/usr/bin/env bash
# Build a macOS application bundle in dist/Rondone.app plus a distributable zip.
#
# By default both architectures are compiled and merged with lipo into a
# universal binary. To save time and resources set RONDONE_ARCHS, e.g.:
#   RONDONE_ARCHS="x86_64" ./scripts/package-macos.sh   # Intel only
#   RONDONE_ARCHS="arm64"  ./scripts/package-macos.sh   # Apple Silicon only
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

VERSION="$(sed -nE 's/^version = "([^"]+)".*/\1/p' Cargo.toml | head -1)"
APP_NAME="Rondone"
DIST="$ROOT/dist"
APP="$DIST/$APP_NAME.app"
ARCHS="${RONDONE_ARCHS:-x86_64 arm64}"

HOST="$(rustc -vV | sed -n 's/^host: //p')"
BINARIES=()
for arch in $ARCHS; do
  case "$arch" in
    x86_64|amd64) target="x86_64-apple-darwin" ;;
    arm64|aarch64) target="aarch64-apple-darwin" ;;
    *) echo "unsupported architecture: $arch (use x86_64 or arm64)" >&2; exit 2 ;;
  esac
  if [ "$target" = "$HOST" ]; then
    # Native architecture: reuse the default cargo target directory
    # (target/release) so the incremental cache shared with `cargo build`,
    # `cargo test` and `cargo run --release` is kept warm.
    cargo build --release
    BINARIES+=("target/release/rondone")
  else
    rustup target add "$target" >/dev/null
    cargo build --release --target "$target"
    BINARIES+=("target/$target/release/rondone")
  fi
done

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

if [ "${#BINARIES[@]}" -eq 1 ]; then
  cp "${BINARIES[0]}" "$APP/Contents/MacOS/rondone"
else
  lipo -create "${BINARIES[@]}" -output "$APP/Contents/MacOS/rondone"
fi

# App icon: rendered from scripts/make-icon.py, no binary assets in the repo.
ICONSET="$DIST/AppIcon.iconset"
rm -rf "$ICONSET"
mkdir -p "$ICONSET"
for spec in \
  "16 icon_16x16.png" "32 icon_16x16@2x.png" \
  "32 icon_32x32.png" "64 icon_32x32@2x.png" \
  "128 icon_128x128.png" "256 icon_128x128@2x.png" \
  "256 icon_256x256.png" "512 icon_256x256@2x.png" \
  "512 icon_512x512.png" "1024 icon_512x512@2x.png"; do
  set -- $spec
  python3 "$ROOT/scripts/make-icon.py" png "$1" "$ICONSET/$2"
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"
rm -rf "$ICONSET"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleDisplayName</key><string>Rondone</string>
  <key>CFBundleExecutable</key><string>rondone</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundleIdentifier</key><string>dev.rondone.app</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleName</key><string>Rondone</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleVersion</key><string>${VERSION}</string>
  <key>CFBundleURLTypes</key>
  <array>
    <dict>
      <key>CFBundleURLName</key><string>Web site URL</string>
      <key>CFBundleURLSchemes</key>
      <array>
        <string>http</string>
        <string>https</string>
      </array>
      <key>LSHandlerRank</key><string>Default</string>
    </dict>
  </array>
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key><string>HTML document</string>
      <key>CFBundleTypeRole</key><string>Viewer</string>
      <key>LSHandlerRank</key><string>Default</string>
      <key>LSItemContentTypes</key>
      <array>
        <string>public.html</string>
        <string>public.xhtml</string>
      </array>
    </dict>
  </array>
  <key>LSApplicationCategoryType</key><string>public.app-category.productivity</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSHumanReadableCopyright</key><string>MIT License</string>
  <key>NSPrincipalClass</key><string>NSApplication</string>
</dict>
</plist>
PLIST

# Ad-hoc signature so the bundle can be launched locally without a developer id.
codesign --force --deep --sign - "$APP" >/dev/null 2>&1 || true

# Distributable archive next to the bundle.
if [ "${#BINARIES[@]}" -eq 2 ]; then
  ARCH_LABEL="universal"
else
  ARCH_LABEL="$(echo "$ARCHS" | tr ' ' '-')"
fi
# Remove zips from earlier builds so `dist/` never ships stale artifacts.
rm -f "$DIST"/rondone-*-macos-*.zip
ZIP="$DIST/rondone-${VERSION}-macos-${ARCH_LABEL}.zip"
ditto -c -k --keepParent "$APP" "$ZIP"

echo "Built $APP"
lipo -info "$APP/Contents/MacOS/rondone"
ls -lh "$ZIP"
