#!/usr/bin/env bash
# bundle_macos.sh — Builds, bundles, and code-signs Twigly.app for macOS.
#
# Usage:
#   ./scripts/bundle_macos.sh [--install] [--identity "Twigly Local Dev"]
#
# Options:
#   --install            Copy Twigly.app to /Applications and symlink ~/.local/bin/twigly
#   --identity <name>    Code signing identity in macOS Keychain (default: "Twigly Local Dev")
#                        Falls back to ad-hoc signing ("-") if the cert is not yet created.

set -Eeuo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
APP_NAME="Twigly"
BUNDLE_ID="dev.twigly.app"
BUNDLE_DIR="${ROOT_DIR}/target/bundle/${APP_NAME}.app"
CONTENTS_DIR="${BUNDLE_DIR}/Contents"
MACOS_DIR="${CONTENTS_DIR}/MacOS"
RESOURCES_DIR="${CONTENTS_DIR}/Resources"

INSTALL=0
SIGN_IDENTITY="${TWIGLY_SIGN_IDENTITY:-Twigly Local Dev}"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --install) INSTALL=1; shift ;;
    --identity) SIGN_IDENTITY="$2"; shift 2 ;;
    -h|--help)
      sed -n '2,10p' "$0"
      exit 0
      ;;
    *)
      printf '[err] Unknown option: %s\n' "$1" >&2
      exit 1
      ;;
  esac
done

printf '[1/5] Building release binary...\n'
(cd "$ROOT_DIR" && cargo build --release)

printf '[2/5] Assembling %s...\n' "$BUNDLE_DIR"
rm -rf "$BUNDLE_DIR"
mkdir -p "$MACOS_DIR" "$RESOURCES_DIR"

cp "${ROOT_DIR}/target/release/twigly" "${MACOS_DIR}/twigly"
cp "${ROOT_DIR}/scripts/twigly-wt.sh" "${RESOURCES_DIR}/twigly-wt.sh"
cp -R "${ROOT_DIR}/assets/photos" "${RESOURCES_DIR}/photos"   # daily panel background
chmod +x "${MACOS_DIR}/twigly" "${RESOURCES_DIR}/twigly-wt.sh"

printf '[3/5] Generating AppIcon.icns...\n'
ICONSET_DIR="$(mktemp -d)/AppIcon.iconset"
mkdir -p "$ICONSET_DIR"
SRC_PNG="${ROOT_DIR}/assets/app_icon.png"
if [[ -f "$SRC_PNG" ]] && command -v sips >/dev/null 2>&1 && command -v iconutil >/dev/null 2>&1; then
  sips -z 16 16     "$SRC_PNG" --out "${ICONSET_DIR}/icon_16x16.png"      >/dev/null
  sips -z 32 32     "$SRC_PNG" --out "${ICONSET_DIR}/icon_16x16@2x.png"   >/dev/null
  sips -z 32 32     "$SRC_PNG" --out "${ICONSET_DIR}/icon_32x32.png"      >/dev/null
  sips -z 64 64     "$SRC_PNG" --out "${ICONSET_DIR}/icon_32x32@2x.png"   >/dev/null
  sips -z 128 128   "$SRC_PNG" --out "${ICONSET_DIR}/icon_128x128.png"    >/dev/null
  sips -z 256 256   "$SRC_PNG" --out "${ICONSET_DIR}/icon_128x128@2x.png" >/dev/null
  sips -z 256 256   "$SRC_PNG" --out "${ICONSET_DIR}/icon_256x256.png"    >/dev/null
  iconutil -c icns "$ICONSET_DIR" -o "${RESOURCES_DIR}/AppIcon.icns"
fi
rm -rf "$(dirname "$ICONSET_DIR")"

printf '[4/5] Writing Info.plist (LSUIElement = true for menu bar app)...\n'
cat > "${CONTENTS_DIR}/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleExecutable</key>
  <string>twigly</string>
  <key>CFBundleIconFile</key>
  <string>AppIcon</string>
  <key>CFBundleIdentifier</key>
  <string>${BUNDLE_ID}</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>${APP_NAME}</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>0.1.0</string>
  <key>CFBundleVersion</key>
  <string>1</string>
  <key>LSMinimumSystemVersion</key>
  <string>13.0</string>
  <key>LSUIElement</key>
  <true/>
  <key>NSHighResolutionCapable</key>
  <true/>
</dict>
</plist>
EOF

printf '[5/5] Code-signing %s...\n' "$BUNDLE_DIR"
if security find-identity -v -p codesigning 2>/dev/null | grep -Fq "\"${SIGN_IDENTITY}\""; then
  codesign --force --deep --sign "$SIGN_IDENTITY" "$BUNDLE_DIR"
  printf '[ok] Signed with Keychain certificate: %s\n' "$SIGN_IDENTITY"
else
  printf '[warn] Keychain cert "%s" not found; falling back to ad-hoc signing (-).\n' "$SIGN_IDENTITY"
  printf '       To persist macOS permissions across rebuilds, create a self-signed Code Signing\n'
  printf '       certificate named "%s" in Keychain Access -> Certificate Assistant -> Create a Certificate.\n' "$SIGN_IDENTITY"
  codesign --force --deep --sign - "$BUNDLE_DIR"
fi

if [[ "$INSTALL" -eq 1 ]]; then
  printf 'Installing to /Applications/%s.app and ~/.local/bin/twigly...\n' "$APP_NAME"
  rm -rf "/Applications/${APP_NAME}.app"
  cp -R "$BUNDLE_DIR" "/Applications/${APP_NAME}.app"
  mkdir -p "${HOME}/.local/bin"
  ln -sf "/Applications/${APP_NAME}.app/Contents/Resources/twigly-wt.sh" "${HOME}/.local/bin/twigly"
  printf '[ok] Installed! Launch from Spotlight ("Twigly") or run `twigly --help`.\n'
else
  printf '[ok] Bundle ready at: %s\n' "$BUNDLE_DIR"
  printf '     Run `open "%s"` to launch into your macOS menu bar, or re-run with `--install`.\n' "$BUNDLE_DIR"
fi
