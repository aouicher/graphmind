#!/usr/bin/env bash
# Tests scripts/install.sh against fake local releases (file:// URLs through
# GRAPHMIND_RELEASE_BASE) in a throwaway HOME: the checksum check against SHA256SUMS.
# Usage: bash scripts/test-install.sh
set -uo pipefail

INSTALL_SH="$(cd "$(dirname "$0")" && pwd)/install.sh"
SANDBOX="$(mktemp -d)"
trap 'rm -rf "$SANDBOX"' EXIT

case "$(uname -s)-$(uname -m)" in
    Darwin-arm64|Darwin-aarch64) ASSET="graphmind-cli-macos-arm64" ;;
    Darwin-x86_64)               ASSET="graphmind-cli-macos-x64" ;;
    Linux-x86_64|Linux-amd64)    ASSET="graphmind-cli-linux-x64" ;;
    *) echo "skipped: install.sh has no prebuilt binary for this platform"; exit 0 ;;
esac

sha256_of() {
    if command -v sha256sum >/dev/null; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi
}

PASS=0 FAIL=0
ok() { PASS=$((PASS + 1)); printf '  ok   %s\n' "$1"; }
ko() { FAIL=$((FAIL + 1)); printf '  FAIL %s\n' "$1"; [ -n "${2:-}" ] && printf '%s\n' "$2" | sed 's/^/       /'; return 0; }

# release TAG SUMS_MODE: a fake release under $SANDBOX/releases/TAG whose SHA256SUMS is
# right, wrong (another hash), missing, or doesn't list the asset.
release() {
    local dir="$SANDBOX/releases/$1" mode="$2" hash
    mkdir -p "$dir"
    printf '#!/bin/sh\necho "graphmind %s"\n' "${1#v}" > "$dir/$ASSET"
    hash="$(sha256_of "$dir/$ASSET")"
    case "$mode" in
        good)     printf '%s  %s\n%s  other-asset\n' "$hash" "$ASSET" "$(printf '0%.0s' {1..64})" > "$dir/SHA256SUMS" ;;
        bad)      printf '%s  %s\n' "$(printf 'a%.0s' {1..64})" "$ASSET" > "$dir/SHA256SUMS" ;;
        unlisted) printf '%s  other-asset\n' "$hash" > "$dir/SHA256SUMS" ;;
        twice)    printf '%s  %s\n%s  %s\n' "$hash" "$ASSET" "$hash" "$ASSET" > "$dir/SHA256SUMS" ;;
        malformed) printf '%s  %s\nnot a checksum line\n' "$hash" "$ASSET" > "$dir/SHA256SUMS" ;;
        missing)  ;;
    esac
}

# run TAG: runs install.sh for TAG in a fresh HOME; sets OUT, CODE and BIN.
run() {
    local home="$SANDBOX/home-$1"
    mkdir -p "$home"
    BIN="$home/bin/graphmind"
    OUT="$(HOME="$home" GRAPHMIND_INSTALL_DIR="$home/bin" GRAPHMIND_RELEASE_BASE="file://$SANDBOX/releases" \
        bash "$INSTALL_SH" "$1" 2>&1)"
    CODE=$?
}

# refused TAG MESSAGE: install.sh fails, prints MESSAGE and installs nothing.
refused() {
    run "$1"
    if [ "$CODE" -ne 0 ] && [ ! -e "$BIN" ] && grep -qF "$2" <<<"$OUT"; then
        ok "$1 is refused: $2"
    else
        ko "$1 should be refused with \"$2\" (exit $CODE, installed: $([ -e "$BIN" ] && echo yes || echo no))" "$OUT"
    fi
}

release v9.9.1 good
release v9.9.2 bad
release v9.9.3 missing
release v9.9.4 unlisted
release v9.9.5 twice
release v9.9.6 malformed

run v9.9.1
if [ "$CODE" -eq 0 ] && [ "$("$BIN" 2>/dev/null)" = "graphmind 9.9.1" ]; then
    ok "v9.9.1 with a matching checksum is installed"
else
    ko "v9.9.1 with a matching checksum should be installed (exit $CODE)" "$OUT"
fi

refused v9.9.2 "Checksum mismatch for $ASSET: expected $(printf 'a%.0s' {1..64}), got"
refused v9.9.3 "this release has no SHA256SUMS"
refused v9.9.4 "$ASSET is not listed in the release's SHA256SUMS"
refused v9.9.5 "$ASSET is listed twice in the release's SHA256SUMS"
refused v9.9.6 "Malformed line in the release's SHA256SUMS"

printf '%d passed, %d failed\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
