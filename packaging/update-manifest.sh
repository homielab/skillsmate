#!/usr/bin/env bash
# Signs the files the app updates itself from and writes latest.json, the file
# the app reads to find them (cargo-packager-updater's format):
#   packaging/update-manifest.sh <dir with the release files> <version>
# Signed, when present in <dir>:
#   SkillsMate_<version>_universal.app.tar.gz   macOS (both architectures)
#   SkillsMate_<version>_x86_64.AppImage        Linux
#   SkillsMate_<version>_x64-setup.exe          Windows
# The notes are that version's lines in app/whats-new.md and whats-new.vi.md.
#
# Each signature is checked against that public half, so a wrong secret stops
# the release instead of shipping files no copy of the app accepts.
#
# Needs minisign and jq. The secret key comes from $UPDATE_SIGN_KEY (the
# base64 of a minisign key file without a password); its public half is PUBKEY
# in app/src/data/self_update.rs.
set -euo pipefail
shopt -s inherit_errexit

DIR="${1:?usage: packaging/update-manifest.sh <dir> <version>}"
VERSION="${2:?usage: packaging/update-manifest.sh <dir> <version>}"
VERSION="${VERSION#v}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BASE="https://github.com/homielab/skillsmate/releases/download/v$VERSION"
: "${UPDATE_SIGN_KEY:?UPDATE_SIGN_KEY is not set}"

work="$(mktemp -d)"
trap 'rm -r "$work"' EXIT
(umask 077 && printf '%s' "$UPDATE_SIGN_KEY" | base64 --decode >"$work/key")
sed -n 's/.*const PUBKEY: &str = "\([^"]*\)".*/\1/p' "$ROOT/app/src/data/self_update.rs" |
  base64 --decode >"$work/pub"
[ -s "$work/pub" ] || { echo "PUBKEY not found in app/src/data/self_update.rs" >&2; exit 1; }

# The lines of "## <version>" in a What's New file, without their dashes.
notes() {
  awk -v version="$VERSION" '
    /^## / { on = ($2 == version); next }
    on && /^- / { sub(/^- /, ""); print }
  ' "$1"
}

# One platform's entry: its download link, format and signature.
entry() {
  local file="$1" format="$2"
  minisign -S -s "$work/key" -m "$DIR/$file" -x "$work/$file.sig" \
    -t "SkillsMate $VERSION $file" >/dev/null </dev/null
  minisign -V -q -p "$work/pub" -m "$DIR/$file" -x "$work/$file.sig" >&2
  jq -n --arg url "$BASE/$file" --arg format "$format" \
    --arg signature "$(base64 <"$work/$file.sig" | tr -d '\n')" \
    '{url: $url, format: $format, signature: $signature}'
}

platforms='{}'
add() {
  local file="$1" format="$2"
  shift 2
  if [ ! -f "$DIR/$file" ]; then
    echo "No $file: that system gets no update file" >&2
    return
  fi
  local one target
  one="$(entry "$file" "$format")"
  for target in "$@"; do
    platforms="$(jq --arg target "$target" --argjson one "$one" '.[$target] = $one' <<<"$platforms")"
  done
}
add "SkillsMate_${VERSION}_universal.app.tar.gz" app macos-aarch64 macos-x86_64
add "SkillsMate_${VERSION}_x86_64.AppImage" appimage linux-x86_64
add "SkillsMate_${VERSION}_x64-setup.exe" nsis windows-x86_64

[ "$platforms" != '{}' ] || { echo "No update file found in $DIR" >&2; exit 1; }

jq -n --arg version "$VERSION" \
  --arg notes "$(notes "$ROOT/app/whats-new.md")" \
  --arg notes_vi "$(notes "$ROOT/app/whats-new.vi.md")" \
  --arg date "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
  --argjson platforms "$platforms" \
  '{version: $version, notes: $notes, notes_vi: $notes_vi, pub_date: $date, platforms: $platforms}' \
  >"$DIR/latest.json"
echo "Wrote $DIR/latest.json for: $(jq -r '.platforms | keys | join(", ")' "$DIR/latest.json")"
