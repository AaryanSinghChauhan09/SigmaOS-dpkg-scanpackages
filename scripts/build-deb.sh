#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# build-deb.sh — build sigmaos-dpkg-scanpackages and pack a Debian
# binary .deb for the SigmaOS Debian overlay.
#
# The binary ships as /usr/bin/sigmaos-dpkg-scanpackages — NOT
# /usr/bin/dpkg-scanpackages — so it cannot collide with dpkg-dev in
# the Debian archive.
#
# Usage: build-deb.sh [--debug] [--output=DIR] [--version=VER]
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

PROFILE="release"
OUT="${ROOT}/dist"
DEB_VERSION="${SIGMAOS_DPKG_SCANPACKAGES_DEB_VERSION:-}"
while [[ $# -gt 0 ]]; do
    case "$1" in
        --debug) PROFILE="debug" ;;
        --output=*) OUT="${1#--output=}" ;;
        --output) shift; OUT="${1:?--output requires an argument}" ;;
        --version=*) DEB_VERSION="${1#--version=}" ;;
        --version) shift; DEB_VERSION="${1:?--version requires an argument}" ;;
        -h|--help)
            echo "usage: build-deb.sh [--debug] [--output=DIR] [--version=VER]"
            exit 0
            ;;
        *) echo "build-deb: unknown option: $1" >&2; exit 2 ;;
    esac
    shift
done

if [[ -z "$DEB_VERSION" ]]; then
    PKG_VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
    DEB_VERSION="${PKG_VERSION}-1"
fi

if command -v dpkg >/dev/null 2>&1; then
    ARCH="$(dpkg --print-architecture)"
else
    ARCH="$(uname -m)"
fi

cargo build --locked --profile "$PROFILE"

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
mkdir -p "${STAGE}/DEBIAN" \
         "${STAGE}/usr/bin" \
         "${STAGE}/usr/share/doc/sigmaos-dpkg-scanpackages"
install -m 755 "target/${PROFILE}/dpkg-scanpackages" \
        "${STAGE}/usr/bin/sigmaos-dpkg-scanpackages"
install -m 644 debian/copyright \
        "${STAGE}/usr/share/doc/sigmaos-dpkg-scanpackages/copyright"

# changelog.Debian.gz — Debian policy changelog for the overlay package.
{
    printf '%s (%s) trixie-sigmaos; urgency=medium\n\n' "sigmaos-dpkg-scanpackages" "$DEB_VERSION"
    printf '  * Initial SigmaOS overlay packaging.\n\n'
    printf ' -- SigmaOS Contributors <sigmaos@users.noreply.github.com>  %s\n' \
        "$(date -u '+%a, %d %b %Y %H:%M:%S %z')"
} | gzip -9n > "${STAGE}/usr/share/doc/sigmaos-dpkg-scanpackages/changelog.Debian.gz"

# Strip ELF payloads — Debian ships stripped binaries (lintian
# unstripped-binary-or-object); shell-script payloads are skipped.
for f in "${STAGE}"/usr/bin/* "${STAGE}"/usr/sbin/* "${STAGE}"/usr/lib/*; do
    [ -f "$f" ] || continue
    if [ "$(head -c 4 "$f" 2>/dev/null | od -An -tx1 | tr -d ' \n')" = "7f454c46" ]; then
        strip --strip-unneeded "$f"
    fi
done

cat > "${STAGE}/DEBIAN/control" <<EOF
Package: sigmaos-dpkg-scanpackages
Version: ${DEB_VERSION}
Architecture: ${ARCH}
Maintainer: SigmaOS Contributors <sigmaos@users.noreply.github.com>
Section: utils
Priority: optional
Depends: libc6
Description: SigmaOS dpkg-scanpackages-compatible Packages indexer
 sigmaos-dpkg-scanpackages scans directories of .deb files and
 generates Debian Packages index files with sorted deb822 stanzas,
 delegating control extraction to dpkg-deb.
EOF

mkdir -p "$OUT"
DEB="${OUT}/sigmaos-dpkg-scanpackages_${DEB_VERSION}_${ARCH}.deb"
dpkg-deb --build -Zxz --root-owner-group "$STAGE" "$DEB" >/dev/null
echo "$DEB"
