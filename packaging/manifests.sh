#!/usr/bin/env bash
# Writes the package-manager manifests of a published release:
#   packaging/manifests.sh <version> [out dir]      (default: target/manifests)
# It reads the release's SHA256SUMS from GitHub (or the file in $SHA256SUMS)
# and fills in the download links and checksums:
#   homebrew/Casks/skillsmate.rb            Homebrew cask (signed dmg)
#   winget/HomieLab.SkillsMate*.yaml        winget manifests (Windows installer)
#   scoop/skillsmate.json                   Scoop manifest (Windows installer)
# Publishing them (a Homebrew tap, a pull request to microsoft/winget-pkgs, a
# Scoop bucket) is done by hand; nothing is pushed from here.
set -euo pipefail

VERSION="${1:?usage: packaging/manifests.sh <version> [out dir]}"
VERSION="${VERSION#v}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${2:-$ROOT/target/manifests}"

REPO="https://github.com/homielab/skillsmate"
BASE="$REPO/releases/download/v$VERSION"
DMG="SkillsMate_${VERSION}_universal.dmg"
EXE="SkillsMate_${VERSION}_x64-setup.exe"
ID="HomieLab.SkillsMate"
PUBLISHER="HomieLab.com"
SHORT="Manage skills.sh skills for your coding agents"
LONG="A fast desktop app for the skills.sh ecosystem. Browse and search skills, see what is installed for each coding agent (Claude Code, Codex, Cursor and many more), and manage skills without the terminal."
WINGET_SCHEMA="1.10.0"

if [ -n "${SHA256SUMS:-}" ]; then
  sums="$(cat "$SHA256SUMS")"
else
  sums="$(curl -fsSL "$BASE/SHA256SUMS")"
fi

# The checksum of a release file, from SHA256SUMS ("<hash>  <name>").
sha() {
  local hash
  hash="$(awk -v name="$1" '{ f = $2; sub(/^[*.\/]+/, "", f); if (f == name) print $1 }' <<<"$sums")"
  if ! [[ "$hash" =~ ^[0-9a-f]{64}$ ]]; then
    echo "no checksum for $1 in SHA256SUMS of v$VERSION" >&2
    exit 1
  fi
  echo "$hash"
}
DMG_SHA="$(sha "$DMG")"
EXE_SHA="$(sha "$EXE")"
EXE_SHA_UPPER="$(tr '[:lower:]' '[:upper:]' <<<"$EXE_SHA")"

mkdir -p "$OUT/homebrew/Casks" "$OUT/winget" "$OUT/scoop"

cat >"$OUT/homebrew/Casks/skillsmate.rb" <<RUBY
cask "skillsmate" do
  version "$VERSION"
  sha256 "$DMG_SHA"

  url "$REPO/releases/download/v#{version}/SkillsMate_#{version}_universal.dmg"
  name "SkillsMate"
  desc "Manage skills.sh skills for coding agents"
  homepage "$REPO"

  livecheck do
    url :url
    strategy :github_latest
  end

  auto_updates true
  depends_on :macos

  app "SkillsMate.app"

  zap trash: [
    "~/Library/Application Support/SkillsMate",
    "~/Library/Saved Application State/com.homielab.SkillsMate.savedState",
  ]
end
RUBY

cat >"$OUT/winget/$ID.yaml" <<YAML
# yaml-language-server: \$schema=https://aka.ms/winget-manifest.version.$WINGET_SCHEMA.schema.json
PackageIdentifier: $ID
PackageVersion: $VERSION
DefaultLocale: en-US
ManifestType: version
ManifestVersion: $WINGET_SCHEMA
YAML

cat >"$OUT/winget/$ID.installer.yaml" <<YAML
# yaml-language-server: \$schema=https://aka.ms/winget-manifest.installer.$WINGET_SCHEMA.schema.json
PackageIdentifier: $ID
PackageVersion: $VERSION
InstallerType: nullsoft
Scope: user
InstallModes:
  - interactive
  - silent
UpgradeBehavior: install
Installers:
  - Architecture: x64
    InstallerUrl: $BASE/$EXE
    InstallerSha256: $EXE_SHA_UPPER
ManifestType: installer
ManifestVersion: $WINGET_SCHEMA
YAML

cat >"$OUT/winget/$ID.locale.en-US.yaml" <<YAML
# yaml-language-server: \$schema=https://aka.ms/winget-manifest.defaultLocale.$WINGET_SCHEMA.schema.json
PackageIdentifier: $ID
PackageVersion: $VERSION
PackageLocale: en-US
Publisher: $PUBLISHER
PublisherUrl: https://homielab.com
PublisherSupportUrl: $REPO/issues
PrivacyUrl: $REPO/blob/main/PRIVACY.md
PackageName: SkillsMate
PackageUrl: $REPO
License: MIT
LicenseUrl: $REPO/blob/main/LICENSE
Copyright: Copyright (c) 2026 HomieLab.com
ShortDescription: $SHORT
Description: $LONG
Moniker: skillsmate
Tags:
  - agent-skills
  - ai
  - claude-code
  - codex
  - developer-tools
  - skills
ReleaseNotesUrl: $REPO/releases/tag/v$VERSION
ManifestType: defaultLocale
ManifestVersion: $WINGET_SCHEMA
YAML

cat >"$OUT/scoop/skillsmate.json" <<JSON
{
    "version": "$VERSION",
    "description": "$SHORT",
    "homepage": "$REPO",
    "license": "MIT",
    "architecture": {
        "64bit": {
            "url": "$BASE/$EXE#/setup.exe",
            "hash": "$EXE_SHA"
        }
    },
    "installer": {
        "file": "setup.exe",
        "args": [
            "/S",
            "/D=\$dir"
        ]
    },
    "uninstaller": {
        "file": "uninstall.exe",
        "args": "/S"
    },
    "bin": "skillsmate.exe",
    "shortcuts": [
        [
            "skillsmate.exe",
            "SkillsMate"
        ]
    ],
    "checkver": {
        "github": "$REPO"
    },
    "autoupdate": {
        "architecture": {
            "64bit": {
                "url": "$REPO/releases/download/v\$version/SkillsMate_\$version_x64-setup.exe#/setup.exe"
            }
        },
        "hash": {
            "url": "\$baseurl/SHA256SUMS"
        }
    }
}
JSON

echo "Wrote the manifests of v$VERSION to $OUT"
