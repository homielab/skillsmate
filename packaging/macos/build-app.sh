#!/usr/bin/env bash
# Builds target/macos/SkillsMate.app, universal (Apple silicon and Intel) and
# unsigned. package-dmg.sh signs it for direct download, build-app-store.sh
# for the Mac App Store.
#
# Usage: packaging/macos/build-app.sh [--features <list>] [--build-number <n>] [--native]
#   --features      Cargo features of the app crate, e.g. app-store
#   --build-number  CFBundleVersion (default: the version)
#   --native        this Mac's architecture only, for a quick local check
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
FEATURES=""
BUILD_NUMBER=""
TARGETS=(aarch64-apple-darwin x86_64-apple-darwin)
while [ $# -gt 0 ]; do
    case "$1" in
        --features) FEATURES="$2"; shift 2 ;;
        --build-number) BUILD_NUMBER="$2"; shift 2 ;;
        --native) TARGETS=("$(rustc -vV | sed -n 's/^host: //p')"); shift ;;
        *) echo "Unknown option: $1" >&2; exit 2 ;;
    esac
done
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -n1)"
BUILD_NUMBER="${BUILD_NUMBER:-$VERSION}"

cd "$ROOT"
export MACOSX_DEPLOYMENT_TARGET=11.0
BINARIES=()
for target in "${TARGETS[@]}"; do
    cargo build --release --locked -p skillsmate --target "$target" ${FEATURES:+--features "$FEATURES"}
    BINARIES+=("target/$target/release/skillsmate")
done

APP="$ROOT/target/macos/SkillsMate.app"
rm -r "$APP" 2>/dev/null || true
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
lipo -create "${BINARIES[@]}" -output "$APP/Contents/MacOS/skillsmate"
cp packaging/macos/AppIcon/AppIcon.icns packaging/macos/AppIcon/Assets.car "$APP/Contents/Resources/"
sed -e "s/@VERSION@/$VERSION/" -e "s/@BUILD@/$BUILD_NUMBER/" packaging/macos/Info.plist \
    > "$APP/Contents/Info.plist"
plutil -lint "$APP/Contents/Info.plist" >/dev/null
echo "Built $APP"
