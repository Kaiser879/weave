#!/bin/sh
# Install a verified Linux release; never enables services or stops sessions.
set -eu
fail() { printf 'weave install: %s\n' "$*" >&2; exit 1; }
usage() {
    cat <<'HELP'
Usage: sh install.sh [--version vX.Y.Z] [--prefix /absolute/path] [--archive FILE]
Default: latest stable release into ${PREFIX:-$HOME/.local}.
--archive installs a local release with its adjacent FILE.sha256 (offline).
End sessions and run `weave shutdown` with the OLD binary before upgrading.
The installer never stops daemons, enables services, or uses sudo.
HELP
}
prefix=${PREFIX:-${HOME:?HOME must be set}/.local}
version=${WEAVE_VERSION:-}
archive=
while [ "$#" -gt 0 ]; do
    case "$1" in
        --help|-h) usage; exit 0 ;;
        --version|--prefix|--archive)
            [ "$#" -ge 2 ] || fail "missing value for $1"
            case "$1" in
                --version) version=$2 ;;
                --prefix) prefix=$2 ;;
                --archive) archive=$2 ;;
            esac
            shift 2 ;;
        *) fail "unknown argument: $1" ;;
    esac
done
case "$prefix" in /*) ;; *) fail 'prefix must be absolute' ;; esac
[ "$(uname -s)" = Linux ] || fail 'only Linux is supported'
case "$(uname -m)" in
    x86_64|amd64) target=x86_64-unknown-linux-gnu ;;
    aarch64|arm64) target=aarch64-unknown-linux-gnu ;;
    *) fail 'supported architectures: x86_64 and aarch64' ;;
esac
for command in tar sha256sum mktemp install; do
    command -v "$command" >/dev/null 2>&1 || fail "required command not found: $command"
done
# GNU/Linux releases need glibc >=2.35 (x86_64), >=2.39 (aarch64).
getconf GNU_LIBC_VERSION >/dev/null 2>&1 || fail 'these releases require glibc; build from source on musl/Alpine'
repo=https://github.com/Kaiser879/weave
if [ -z "$archive" ]; then
    command -v curl >/dev/null 2>&1 || fail 'curl is required to download releases'
    if [ -z "$version" ]; then
        effective=$(curl --proto '=https' --proto-redir '=https' --tlsv1.2 -fLsS --retry 3 \
            -o /dev/null -w '%{url_effective}' "$repo/releases/latest") || fail 'cannot resolve latest release'
        case "$effective" in "$repo/releases/tag/"*) version=${effective##*/} ;; *) fail 'no stable release found' ;; esac
    fi
elif [ -z "$version" ]; then
    fail '--archive requires --version'
fi
printf '%s\n' "$version" | grep -Eq '^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z]+([.-][0-9A-Za-z]+)*)?$' || fail 'expected a version such as v0.1.0 or v0.2.0-rc.1'
package=weave-$version-$target
asset=$package.tar.gz
tmp=$(mktemp -d "${TMPDIR:-/tmp}/weave-install.XXXXXXXX")
staged=
cleanup() { [ -z "$staged" ] || rm -f -- "$staged"; rm -rf -- "$tmp"; }
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
if [ -n "$archive" ]; then
    cp -- "$archive" "$tmp/$asset"
    cp -- "$archive.sha256" "$tmp/checksum"
else
    for name in "$asset" "$asset.sha256"; do
        curl --proto '=https' --proto-redir '=https' --tlsv1.2 -fLsS --retry 3 \
            "$repo/releases/download/$version/$name" -o "$tmp/$name" || fail "download failed: $name"
    done
    mv -- "$tmp/$asset.sha256" "$tmp/checksum"
fi
# Read only the digest, never execute checksum-supplied paths.
expected=$(cut -d ' ' -f 1 "$tmp/checksum")
[ "${#expected}" -eq 64 ] || fail 'invalid SHA-256 checksum'
case "$expected" in *[!0-9a-f]*) fail 'invalid SHA-256 checksum' ;; esac
actual=$(sha256sum "$tmp/$asset")
[ "${actual%% *}" = "$expected" ] || fail 'SHA-256 checksum mismatch; nothing installed'
# Extract named files to stdout, not archive-controlled filesystem paths.
for file in bin/weave README.md docs/limits.md docs/development.md docs/releases.md packaging/weave.service; do
    mkdir -p -- "$tmp/unpacked/$(dirname "$file")"
    tar -xOzf "$tmp/$asset" -- "$package/$file" > "$tmp/unpacked/$file" || fail "archive is missing $file"
done
chmod 755 "$tmp/unpacked/bin/weave"
installed_version=$("$tmp/unpacked/bin/weave" --version) || fail 'binary cannot run on this host (check glibc compatibility)'
[ "$installed_version" = "weave ${version#v}" ] || fail 'binary version does not match requested release'
printf '%s\n' 'Before upgrading: end sessions and run weave shutdown with the old binary.'
mkdir -p -- "$prefix/bin"
for doc in README.md docs/limits.md docs/development.md docs/releases.md; do
    install -Dm644 "$tmp/unpacked/$doc" "$prefix/share/doc/weave/$doc"
done
install -Dm644 "$tmp/unpacked/packaging/weave.service" "$prefix/share/weave/weave.service"
# Rename a completed file on the same filesystem; do not truncate running executables.
staged=$(mktemp "$prefix/bin/.weave.XXXXXXXX")
install -m755 "$tmp/unpacked/bin/weave" "$staged"
mv -fT -- "$staged" "$prefix/bin/weave"
staged=
printf 'Installed %s to %s/bin/weave\nAdd %s/bin to PATH.\n' "$version" "$prefix" "$prefix"
printf '%s\n' 'No service enabled. The supplied optional service assumes ~/.local/bin/weave.'
