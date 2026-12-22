#!/usr/bin/env bash
#
# Build the source packages for the Launchpad PPA (ppa:homielab/skillsmate) in
# dist/ppa/: one per Ubuntu series, from one upstream tarball.
#
#   packaging/build-source.sh SkillsMate_<version>_amd64.deb            # signed
#   packaging/build-source.sh SkillsMate_<version>_amd64.deb -us -uc    # unsigned
#
# The .deb is the one the release workflow published. Launchpad's builders
# have no network and an older Rust than the app needs, so its files go into
# the tarball as prebuilt/ beside the source of the tag, and debian/rules only
# copies them. Needs Linux: dpkg-dev, debhelper.
#
# SERIES defaults to the list at the top of .github/workflows/ppa.yml. Each
# series gets the version of debian/changelog plus "~<series>"
# (0.5.1-0ppa1~noble), because Launchpad takes a version once per PPA; the top
# changelog entry is rewritten for it in the build copy, never in
# debian/changelog itself.
#
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
DEB=${1:?usage: build-source.sh <SkillsMate_version_amd64.deb> [dpkg-buildpackage options]}
shift
[[ -f $DEB ]] || { echo "No such file: $DEB" >&2; exit 1; }
DEB=$(cd "$(dirname "$DEB")" && pwd)/$(basename "$DEB")

NAME=skills-mate
VERSION=$(sed -n 's/^version = "\([0-9.]*\)"$/\1/p' "$ROOT/Cargo.toml" | head -1)
DEB_VERSION=$(dpkg-parsechangelog -l "$ROOT/debian/changelog" -S Version)
OUT=${OUT:-$ROOT/dist/ppa}
SERIES=${SERIES:-$(sed -n 's/^  SERIES: *"\{0,1\}\([a-z ]*\)"\{0,1\} *$/\1/p' "$ROOT/.github/workflows/ppa.yml")}
read -ra SERIES <<<"$SERIES"

((${#SERIES[@]})) || { echo "No Ubuntu series to build for (SERIES)." >&2; exit 1; }
for s in "${SERIES[@]}"; do
  [[ $s =~ ^[a-z]+$ ]] || { echo "Not an Ubuntu series name: $s" >&2; exit 1; }
done
[[ ${DEB_VERSION%%-*} == "$VERSION" ]] || {
  echo "debian/changelog is at $DEB_VERSION but Cargo.toml says $VERSION." >&2
  echo "Add an entry first:  dch -v $VERSION-0ppa1 -D ${SERIES[0]} \"New upstream release.\"" >&2
  exit 1
}
built=$(dpkg-deb -f "$DEB" Version)
[[ $built == "$VERSION" ]] || { echo "$DEB is version $built, not $VERSION." >&2; exit 1; }

WORK=$(mktemp -d -t sm-src.XXXXXX)
trap 'rm -rf "$WORK"' EXIT
SRC=$WORK/$NAME-$VERSION

# upstream tarball: the source git knows about, plus the built files
mkdir "$SRC"
(cd "$ROOT" && git ls-files -co --exclude-standard -z -- . ':!debian' ':!.github' ':!dist' |
  tar --null -T - -cf -) | tar -xf - -C "$SRC"
dpkg-deb -x "$DEB" "$SRC/prebuilt"
[[ -x $SRC/prebuilt/usr/bin/skillsmate ]] || { echo "$DEB has no usr/bin/skillsmate." >&2; exit 1; }
STAMP=$(cd "$ROOT" && git log -1 --format=%ct) # reproducible, and not "ancient" to lintian
tar -C "$WORK" --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$STAMP" \
  -cJf "$WORK/${NAME}_$VERSION.orig.tar.xz" "$NAME-$VERSION"

# packaging, once per series; every upload carries the same tarball (-sa), so
# Launchpad takes them in any order
for s in "${SERIES[@]}"; do
  rm -rf "$SRC/debian"
  cp -a "$ROOT/debian" "$SRC/debian"
  sed -i "1s/^$NAME ([^)]*) [^;]*;/$NAME ($DEB_VERSION~$s) $s;/" "$SRC/debian/changelog"
  (cd "$SRC" && dpkg-buildpackage -S -d -sa "$@")
done

mkdir -p "$OUT"
rm -f "$OUT/${NAME}"_*
cp "$WORK/${NAME}_$VERSION.orig.tar.xz" "$WORK/${NAME}_$DEB_VERSION"~* "$OUT/"
echo "Source packages in $OUT:"
ls -1 "$OUT" | sed 's/^/  /'
