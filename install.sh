#!/bin/sh
# Install an official native release, or an explicitly verified offline archive.
set -eu

fail() { printf '%s\n' "ModelPrepper installer: $*" >&2; exit 1; }
version=latest
install_dir="${HOME:?HOME is required}/.local/bin"
archive=
checksum=
checksum512=
source_commit=
while [ "$#" -gt 0 ]; do
    case "$1" in
        --version|--install-dir|--archive|--sha256|--sha512|--verify-online-source)
            [ "$#" -ge 2 ] || fail "$1 requires a value"
            case "$1" in
                --version) version=$2 ;; --install-dir) install_dir=$2 ;;
                --archive) archive=$2 ;; --sha256) checksum=$2 ;;
                --sha512) checksum512=$2 ;;
                --verify-online-source)
                    [ -z "$source_commit" ] || fail 'duplicate source commit'
                    case "$2" in *[!0123456789abcdef]*) fail 'invalid source commit' ;; esac
                    [ "${#2}" -eq 40 ] || fail 'expected a full source commit'
                    source_commit=$2 ;;
            esac
            shift 2 ;;
        --help)
            printf '%s\n' 'Usage: sh install.sh [--version v0.1.0] [--install-dir DIR]' \
                'Online provenance: add --verify-online-source COMMIT with an explicit --version (requires gh)' \
                'Offline: sh install.sh --version v0.1.0 --archive FILE --sha256 HEX [--sha512 HEX]' \
                'Installs a native binary only. No vault, models, or schedule are created.'
            exit 0 ;;
        *) fail "unknown option: $1" ;;
    esac
done
if [ -n "$source_commit" ]; then
    [ "$version" != latest ] || fail 'online verification requires an explicit version'
    command -v gh >/dev/null 2>&1 || fail 'online verification requires GitHub CLI'
fi
[ -n "$install_dir" ] || fail 'install directory cannot be empty'
case "$(uname -s):$(uname -m)" in
    Linux:x86_64) target=x86_64-unknown-linux-gnu ;;
    Linux:aarch64|Linux:arm64) target=aarch64-unknown-linux-gnu ;;
    Darwin:x86_64)
        # A shell running under Rosetta reports x86_64 on Apple silicon.
        [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || true)" = 1 ] ||
            fail 'macOS requires Apple silicon (M1 or newer). Intel Macs are unsupported.'
        target=aarch64-apple-darwin ;;
    Darwin:arm64) target=aarch64-apple-darwin ;;
    *) fail 'supported platforms: Linux x64/ARM64 and macOS on Apple silicon (M1 or newer)' ;;
esac
if command -v sha256sum >/dev/null 2>&1; then
    hash_file() { sha256sum "$1" | awk '{print $1}'; }
elif command -v shasum >/dev/null 2>&1; then
    hash_file() { shasum -a 256 "$1" | awk '{print $1}'; }
else
    fail 'sha256sum or shasum is required'
fi
if command -v sha512sum >/dev/null 2>&1; then
    hash_file_512() { sha512sum "$1" | awk '{print $1}'; }
elif command -v shasum >/dev/null 2>&1; then
    hash_file_512() { shasum -a 512 "$1" | awk '{print $1}'; }
else
    hash_file_512() { fail 'sha512sum or shasum is required'; }
fi
work=$(mktemp -d "${TMPDIR:-/tmp}/modelprepper-install.XXXXXX")
case "$work" in /*) ;; *) work="$(pwd)/$work" ;; esac
candidate=
license_candidate=
license_backup=
cleanup() {
    [ -z "$candidate" ] || rm -f "$candidate"
    [ -z "$license_candidate" ] || rm -f "$license_candidate"
    [ -z "$license_backup" ] || rm -f "$license_backup"
    rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
fetch() {
    url=$1
    dest=$2
    max_bytes=${3:-134217728}
    command -v curl >/dev/null 2>&1 ||
        fail 'curl is required for online installation; offline installation needs no network'
    hop=0
    while [ "$hop" -le 5 ]; do
        case "$url" in
            https://api.github.com/*|https://github.com/*|https://objects.githubusercontent.com/*|https://release-assets.githubusercontent.com/*)
                host_port=${url#https://}
                host_port=${host_port%%/*}
                case "$host_port" in
                    *@*|*:*) fail 'Release URL or redirect is outside the allowed GitHub HTTPS origins.' ;;
                esac
                ;;
            *) fail 'Release URL or redirect is outside the allowed GitHub HTTPS origins.' ;;
        esac
        hdr="$work/fetch.headers"
        part="$work/fetch.part"
        rm -f -- "$hdr" "$part"
        curl --disable --globoff --fail --silent --show-error --proto '=https' \
            --tlsv1.2 --max-filesize "$max_bytes" --dump-header "$hdr" \
            --connect-timeout 10 --max-time 120 --output "$part" "$url" || return $?
        if [ -s "$hdr" ]; then
            status=$(awk '
                /^HTTP\/[0-9]/ { code=$2 }
                END { sub(/\r$/, "", code); print code }
            ' "$hdr")
            case "$status" in
                301|302|303|307|308)
                    [ "$hop" -lt 5 ] || fail 'Release endpoint exceeded redirect limit.'
                    loc=$(awk '
                        /^HTTP\/[0-9]/ { loc="" }
                        tolower($1)=="location:" {
                            line=$0
                            sub(/^[^:]*:[[:space:]]*/, "", line)
                            sub(/\r$/, "", line)
                            loc=line
                        }
                        END { print loc }
                    ' "$hdr")
                    [ -n "$loc" ] || fail 'Redirect has no valid Location header.'
                    case "$loc" in
                        https://*) url=$loc ;;
                        //*) url="https:$loc" ;;
                        /*)
                            origin=${url#https://}
                            origin="https://${origin%%/*}"
                            url="$origin$loc"
                            ;;
                        *) fail 'Redirect has no valid Location header.' ;;
                    esac
                    hop=$((hop + 1))
                    continue
                    ;;
            esac
        fi
        size=$(wc -c < "$part")
        [ "$size" -le "$max_bytes" ] || fail 'Release download exceeds the safety byte limit.'
        mv -f -- "$part" "$dest"
        return 0
    done
    fail 'Release endpoint exceeded redirect limit.'
}
if [ -n "$archive" ]; then
    [ "$version" != latest ] || fail 'offline installation requires --version'
    [ -n "$checksum" ] || fail 'offline installation requires --sha256 from trusted release checksums'
else
    [ -z "$checksum" ] || fail '--sha256 is only supported with --archive'
    [ -z "$checksum512" ] || fail '--sha512 is only supported with --archive'
    if [ "$version" = latest ]; then
        fetch https://api.github.com/repos/blisspixel/ModelPrepper/releases/latest "$work/release.json" 1048576 || \
            fail 'no stable release could be resolved; build from source or specify a published version'
        if command -v jq >/dev/null 2>&1; then
            if jq -e '(.draft == true) or (.prerelease == true)' "$work/release.json" >/dev/null 2>&1; then
                fail 'latest release is a prerelease or draft; specify an explicit --version'
            fi
            version=$(jq -r '.tag_name // ""' "$work/release.json" 2>/dev/null || true)
        else
            parsed=$(awk '
                {
                    text = text $0 "\n"
                }
                END {
                    len = length(text)
                    depth = 0
                    in_str = 0
                    esc = 0
                    after_colon = 0
                    key = ""
                    expect_val = ""
                    draft = "false"
                    prerelease = "false"
                    tag = ""
                    i = 1
                    while (i <= len) {
                        c = substr(text, i, 1)
                        if (in_str) {
                            if (esc) {
                                esc = 0
                                if (depth == 1 && expect_val == "tag_name") sbuf = sbuf c
                            } else if (c == "\\") {
                                esc = 1
                            } else if (c == "\"") {
                                in_str = 0
                                if (depth == 1 && !after_colon && expect_val == "") {
                                    key = sbuf
                                } else if (depth == 1 && expect_val == "tag_name") {
                                    if (tag == "") tag = sbuf
                                    expect_val = ""
                                }
                            } else if (depth == 1) {
                                sbuf = sbuf c
                            }
                        } else {
                            if (c == "{" || c == "[") {
                                depth++
                            } else if (c == "}" || c == "]") {
                                depth--
                                if (depth == 1 && expect_val != "") expect_val = ""
                            } else if (c == "\"") {
                                in_str = 1
                                sbuf = ""
                            } else if (depth == 1 && c == ":") {
                                after_colon = 1
                                if (key == "tag_name" || key == "draft" || key == "prerelease") {
                                    expect_val = key
                                }
                                key = ""
                            } else if (depth == 1 && c == ",") {
                                after_colon = 0
                                expect_val = ""
                                key = ""
                            } else if (depth == 1 && expect_val != "" && c !~ /[ \t\r\n]/) {
                                if (expect_val == "draft" && substr(text, i, 4) == "true") {
                                    draft = "true"
                                    expect_val = ""
                                } else if (expect_val == "prerelease" && substr(text, i, 4) == "true") {
                                    prerelease = "true"
                                    expect_val = ""
                                } else {
                                    expect_val = ""
                                }
                            }
                        }
                        i++
                    }
                    print draft "\t" prerelease "\t" tag
                }
            ' "$work/release.json")
            IFS='	' read -r is_draft is_pre version <<EOF
$parsed
EOF
            if [ "$is_draft" = "true" ] || [ "$is_pre" = "true" ]; then
                fail 'latest release is a prerelease or draft; specify an explicit --version'
            fi
        fi
        case "$version" in
            *-*|v0.1.0|'') fail 'no stable release could be resolved; build from source or specify a published version' ;;
        esac
    fi
fi
case "$version" in *[!0123456789a-zA-Z.-]*) fail 'invalid version' ;; esac
printf '%s\n' "$version" | LC_ALL=C grep -Eq '^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-(0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*)(\.(0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*))*)?$' || fail 'version must be a release tag such as v0.2.0'
asset="modelprepper-$version-$target.tar.gz"
staged_archive="$work/$asset"
if [ -z "$archive" ]; then
    base="https://github.com/blisspixel/ModelPrepper/releases/download/$version"
    fetch "$base/SHA256SUMS" "$work/SHA256SUMS" 262144 || fail 'release checksums are unavailable'
    checksum=$(awk -v name="$asset" 'NF==2 && $2==name { if(length($1)!=64 || $1 ~ /[^0-9a-f]/) exit 2; count++; hash=$1 } END { if(count!=1) exit 1; print hash }' "$work/SHA256SUMS") || fail 'release checksum entry is missing, invalid, or duplicated'
    fetch "$base/$asset" "$staged_archive" 134217728 ||
        fail "Could not download $asset. Check the connection and release version, then retry or install offline with --archive and --sha256."
    if fetch "$base/SHA512SUMS" "$work/SHA512SUMS" 262144 2>/dev/null; then
        checksum512=$(awk -v name="$asset" 'NF==2 && $2==name { if(length($1)!=128 || $1 ~ /[^0-9a-f]/) exit 2; count++; hash=$1 } END { if(count!=1) exit 1; print hash }' "$work/SHA512SUMS") || fail 'release SHA-512 checksum entry is missing, invalid, or duplicated'
    fi
else
    [ -f "$archive" ] && [ ! -L "$archive" ] || fail 'archive does not exist'
    [ "$(wc -c < "$archive")" -le 134217728 ] || fail 'archive exceeds the 128 MiB installer limit'
    cp -- "$archive" "$staged_archive"
fi
archive="$staged_archive"
printf '%s\n' "$checksum" | LC_ALL=C grep -Eq '^[0-9a-f]{64}$' || fail 'SHA-256 must be 64 lowercase hexadecimal characters'
[ -f "$archive" ] || fail 'archive does not exist'
[ "$(hash_file "$archive")" = "$checksum" ] || fail 'archive checksum mismatch; existing installation was retained'
if [ -n "$checksum512" ]; then
    printf '%s\n' "$checksum512" | LC_ALL=C grep -Eq '^[0-9a-f]{128}$' || fail 'SHA-512 must be 128 lowercase hexadecimal characters'
    [ "$(hash_file_512 "$archive")" = "$checksum512" ] || fail 'archive SHA-512 checksum mismatch; existing installation was retained'
fi
if [ -n "$source_commit" ]; then
    GH_PROMPT_DISABLED=1 gh attestation verify "$archive" --hostname github.com \
        --repo blisspixel/ModelPrepper --deny-self-hosted-runners \
        --signer-workflow blisspixel/ModelPrepper/.github/workflows/release.yml \
        --source-ref "refs/tags/$version" --source-digest "$source_commit" ||
        fail 'release provenance verification failed'
fi
expected_entries=$(printf '%s\n' LICENSE modelprepper)
# Cap tar listing output against tiny gzip bombs while preserving tar's exit status.
rm -f -- "$work/tar-status"
(
    if tar -tzf "$archive"; then
        printf 'ok' > "$work/tar-status"
    else
        printf 'failed' > "$work/tar-status"
    fi
) | head -c 65537 > "$work/entries"
[ "$(wc -c < "$work/entries")" -le 65536 ] || fail 'archive listing failed'
[ "$(cat "$work/tar-status")" = ok ] || fail 'archive listing failed'
[ "$(LC_ALL=C sort "$work/entries")" = "$expected_entries" ] || fail 'archive must contain exactly modelprepper and LICENSE'
rm -f -- "$work/tar-status"
(
    if tar -tvzf "$archive"; then
        printf 'ok' > "$work/tar-status"
    else
        printf 'failed' > "$work/tar-status"
    fi
) | head -c 65537 > "$work/details"
[ "$(wc -c < "$work/details")" -le 65536 ] || fail 'archive inspection failed'
[ "$(cat "$work/tar-status")" = ok ] || fail 'archive inspection failed'
[ "$(cut -c1 "$work/details")" = "$(printf '%s\n' '-' '-')" ] || fail 'archive entries must be regular files'
# Cap each output before it reaches disk. Do not parse platform-specific tar
# listing columns or trust an archive's claimed decompressed size.
for entry in modelprepper LICENSE; do
    rm -f -- "$work/extract-status"
    (
        if tar -xOzf "$archive" "$entry"; then
            printf 'ok' > "$work/extract-status"
        else
            printf 'failed' > "$work/extract-status"
        fi
    ) | head -c 134217729 > "$work/$entry"
    [ "$(wc -c < "$work/$entry")" -le 134217728 ] || fail 'archive entry exceeds the 128 MiB installer limit'
    [ "$(cat "$work/extract-status")" = ok ] || fail 'archive extraction failed'
done
[ -f "$work/modelprepper" ] && [ ! -L "$work/modelprepper" ] || fail 'invalid executable entry'
chmod 755 "$work/modelprepper"
actual_version=$("$work/modelprepper" --version) ||
    fail 'binary version check failed to run successfully. Check platform and runtime compatibility.'
[ "$actual_version" = "modelprepper ${version#v}" ] || fail 'binary version does not match release tag'
case "$install_dir" in /*) ;; *) install_dir="$(pwd)/$install_dir" ;; esac
while [ "$install_dir" != / ]; do
    case "$install_dir" in
        */) install_dir=${install_dir%/} ;;
        *) break ;;
    esac
done
case "$install_dir" in
    *[[:cntrl:]]*) fail 'install directory cannot contain control characters' ;;
esac
case "/$install_dir/" in */../*|*/./*) fail 'install directory cannot contain dot segments' ;; esac
walk=$install_dir
while [ "$walk" != / ]; do
    [ ! -L "$walk" ] || fail 'install directory cannot have symlink ancestors'
    walk=$(dirname "$walk")
done
[ ! -L "$install_dir/modelprepper" ] && [ ! -d "$install_dir/modelprepper" ] || fail 'existing executable cannot be a symlink or directory'
[ ! -L "$install_dir/modelprepper.LICENSE" ] && [ ! -d "$install_dir/modelprepper.LICENSE" ] || fail 'existing license cannot be a symlink or directory'
[ ! -e "$install_dir/modelprepper.LICENSE" ] || [ -f "$install_dir/modelprepper.LICENSE" ] || fail 'existing license must be a regular file'
mkdir -p -- "$install_dir"
license_candidate=$(mktemp "$install_dir/.modelprepper-license.XXXXXX")
cp -- "$work/LICENSE" "$license_candidate"
chmod 644 "$license_candidate"
candidate=$(mktemp "$install_dir/.modelprepper.XXXXXX")
cp -- "$work/modelprepper" "$candidate"
chmod 755 "$candidate"
# Publish the executable last. Keep the previous license on the same filesystem
# until the executable rename succeeds, even if the temporary disk fills up.
license="$install_dir/modelprepper.LICENSE"
if [ -f "$license" ]; then
    license_backup=$(mktemp "$install_dir/.modelprepper-license-backup.XXXXXX")
    cp -p -- "$license" "$license_backup"
fi
# Do not let cancellation run EXIT cleanup midway through publication or
# rollback. The rename commands inherit the ignored signals from the shell.
trap '' HUP INT TERM
mv -f -- "$license_candidate" "$license"
license_candidate=
if ! mv -f -- "$candidate" "$install_dir/modelprepper"; then
    if [ -n "$license_backup" ]; then
        restore=$license_backup
        license_backup=
        mv -f -- "$restore" "$license" ||
            fail "executable replacement failed and the previous license remains at $restore"
    else
        rm -f -- "$license" || fail "executable replacement failed and the new license remains at $license"
    fi
    fail 'executable replacement failed. Previous license state restored.'
fi
candidate=
trap 'exit 1' HUP INT TERM
printf '%s\n' "Installed ModelPrepper ${version#v} at $install_dir/modelprepper"
case ":${PATH:-}:" in *":$install_dir:"*) ;; *) printf '%s\n' "Add $install_dir to PATH, or run the executable by its full path." ;; esac
case "$version" in
    v0.[0-4].*) printf '%s\n' 'Next: modelprepper config init --output config.local.toml --catalog catalog --volume models' ;;
    *) printf '%s\n' 'New vault? Run modelprepper setup to preview local storage.' ;;
esac
