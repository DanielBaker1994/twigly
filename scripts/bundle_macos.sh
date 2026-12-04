#!/usr/bin/env bash
# bundle_macos.sh — build, assemble and sign a FRESH target/bundle/Twigly.app.
#
# Never touches /Applications or running processes: `make install` owns that.
#
# Signing: a stable identity keeps macOS permissions across rebuilds — TWIGLY_SIGN_IDENTITY,
# else a "Developer ID Application" cert, else the first valid codesigning cert in the
# keychain (the shared "kitchen-sink codesign" cert bansho and murmur use), else ad-hoc
# (permissions reset on every build). Same rule as murmur's and bansho's builds.
set -Eeuo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
APP_NAME="Twigly"
BUNDLE_ID="dev.twigly.app"
BUNDLE_DIR="${ROOT_DIR}/target/bundle/${APP_NAME}.app"
CONTENTS_DIR="${BUNDLE_DIR}/Contents"
MACOS_DIR="${CONTENTS_DIR}/MacOS"
RESOURCES_DIR="${CONTENTS_DIR}/Resources"
export PATH="/opt/homebrew/bin:/usr/local/bin:$PATH"

sign_id() {
  [[ -n "${TWIGLY_SIGN_IDENTITY:-}" ]] && { echo "$TWIGLY_SIGN_IDENTITY"; return; }
  local ids id
  ids="$(security find-identity -v -p codesigning 2>/dev/null || true)"
  id="$(printf '%s\n' "$ids" | grep "Developer ID Application" | head -1 | sed -E 's/.*"(.*)".*/\1/' || true)"
  [[ -n "$id" ]] || id="$(printf '%s\n' "$ids" | grep '"' | head -1 | sed -E 's/.*"(.*)".*/\1/' || true)"
  echo "${id:--}"
}
SIGN="$(sign_id)"

printf '[1/4] cargo build --release\n'
(cd "$ROOT_DIR" && cargo build --release)

printf '[2/4] assembling %s\n' "$BUNDLE_DIR"
rm -rf "$BUNDLE_DIR"          # never patch an old bundle: no stale signatures
mkdir -p "$MACOS_DIR" "$RESOURCES_DIR"
cp "${ROOT_DIR}/target/release/twigly" "${MACOS_DIR}/twigly"
cp "${ROOT_DIR}/scripts/twigly-wt.sh" "${RESOURCES_DIR}/twigly-wt.sh"
cp "${ROOT_DIR}/scripts/setup.sh" "${RESOURCES_DIR}/setup.sh"   # install hook run by ~/.dotfiles/setup.sh apps
cp -R "${ROOT_DIR}/assets/photos" "${RESOURCES_DIR}/photos"   # daily panel background
chmod +x "${MACOS_DIR}/twigly" "${RESOURCES_DIR}/twigly-wt.sh" "${RESOURCES_DIR}/setup.sh"
printf 'APPL????' > "${CONTENTS_DIR}/PkgInfo"

# icon: cached in target/, re-rendered only when app_icon.png changes
ICNS="${ROOT_DIR}/target/AppIcon.icns"
SRC_PNG="${ROOT_DIR}/assets/app_icon.png"
if [[ -f "$SRC_PNG" ]] && { [[ ! -f "$ICNS" ]] || [[ "$SRC_PNG" -nt "$ICNS" ]]; }; then
  ICONSET_DIR="$(mktemp -d)/AppIcon.iconset"
  mkdir -p "$ICONSET_DIR"
  for n in 16 32 128 256 512; do
    sips -z "$n" "$n" "$SRC_PNG" --out "${ICONSET_DIR}/icon_${n}x${n}.png" >/dev/null
    sips -z $((n * 2)) $((n * 2)) "$SRC_PNG" --out "${ICONSET_DIR}/icon_${n}x${n}@2x.png" >/dev/null
  done
  iconutil -c icns "$ICONSET_DIR" -o "$ICNS"
  rm -rf "$(dirname "$ICONSET_DIR")"
fi
[[ -f "$ICNS" ]] && cp "$ICNS" "${RESOURCES_DIR}/AppIcon.icns"

VERSION="1.0.$(git -C "$ROOT_DIR" rev-list --count HEAD 2>/dev/null || echo 0)"   # same scheme as bansho: 1.0.<commits>
printf '[3/4] Info.plist (LSUIElement = true for menu bar app)\n'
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
  <string>${VERSION}</string>
  <key>CFBundleVersion</key>
  <string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key>
  <string>13.0</string>
  <key>LSUIElement</key>
  <true/>
  <key>NSHighResolutionCapable</key>
  <true/>
</dict>
</plist>
EOF

printf '[4/4] signing [%s]\n' "$SIGN"
# Detritus that makes codesign refuse ("resource fork, Finder information, or similar
# detritus not allowed"): extended attributes, Finder files, half-written *.cstemp.
find "$BUNDLE_DIR" \( -name '.DS_Store' -o -name '*.cstemp' \) -delete
xattr -cr "$BUNDLE_DIR"
codesign --force --sign "$SIGN" --identifier "$BUNDLE_ID" --timestamp=none "$BUNDLE_DIR" \
  2> >(grep -v 'replacing existing signature' >&2)
codesign --verify --strict "$BUNDLE_DIR"
printf '[ok] built %s\n' "$BUNDLE_DIR"
[[ "$SIGN" == - ]] && printf '[warn] ad-hoc signature: macOS will re-ask for permissions after every build\n' >&2
exit 0
