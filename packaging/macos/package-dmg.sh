#!/usr/bin/env bash
# Signs target/macos/SkillsMate.app with a Developer ID, notarizes it, and
# wraps it in target/macos/SkillsMate_<version>_universal.dmg, notarized too.
# Beside it goes SkillsMate_<version>_universal.app.tar.gz, the same app as
# the file the app updates itself from.
# Without APPLE_SIGNING_IDENTITY it signs ad hoc and skips notarization.
#
# Usage: packaging/macos/build-app.sh && packaging/macos/package-dmg.sh
#
# Environment:
#   APPLE_SIGNING_IDENTITY  "Developer ID Application: …", in the keychain
#   APPLE_API_KEY           App Store Connect API key ID, for notarization
#   APPLE_API_ISSUER        its issuer ID
#   APPLE_API_KEY_PATH      the .p8 file
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -n1)"
OUT="$ROOT/target/macos"
APP="$OUT/SkillsMate.app"
DMG="$OUT/SkillsMate_${VERSION}_universal.dmg"
IDENTITY="${APPLE_SIGNING_IDENTITY:-}"

notarize() {
    xcrun notarytool submit "$1" --key "$APPLE_API_KEY_PATH" --key-id "$APPLE_API_KEY" \
        --issuer "$APPLE_API_ISSUER" --wait
}

test -d "$APP" || { echo "Run build-app.sh first" >&2; exit 1; }

if [ -n "$IDENTITY" ]; then
    codesign --force --options runtime --timestamp --sign "$IDENTITY" "$APP"
    ZIP="$OUT/SkillsMate.zip"
    ditto -c -k --keepParent "$APP" "$ZIP"
    notarize "$ZIP"
    rm "$ZIP"
    xcrun stapler staple "$APP"
else
    # Ad-hoc signature, so Apple Silicon Macs accept the bundle.
    codesign --force --sign - "$APP"
fi

# The update file: the .app as it will run (signed, with its notarization
# ticket), in a tar the app unpacks over its own copy.
UPDATE="$OUT/SkillsMate_${VERSION}_universal.app.tar.gz"
COPYFILE_DISABLE=1 tar -czf "$UPDATE" -C "$OUT" SkillsMate.app

STAGE="$OUT/dmg"
rm -r "$STAGE" 2>/dev/null || true
rm "$DMG" 2>/dev/null || true
mkdir -p "$STAGE"
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
hdiutil create -volname SkillsMate -srcfolder "$STAGE" -ov -format UDZO "$DMG" >/dev/null
rm -r "$STAGE"

if [ -n "$IDENTITY" ]; then
    codesign --force --timestamp --sign "$IDENTITY" "$DMG"
    notarize "$DMG"
    xcrun stapler staple "$DMG"
    spctl -a -vv -t open --context context:primary-signature "$DMG"
fi
echo "Built $DMG and $UPDATE"
