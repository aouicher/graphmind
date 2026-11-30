#!/usr/bin/env bash
# Tests scripts/install.sh against fake local releases (file:// URLs through
# GRAPHMIND_RELEASE_BASE) in a throwaway HOME: the checksum check against SHA256SUMS.
# Usage: bash scripts/test-install.sh
set -uo pipefail

INSTALL_SH="$(cd "$(dirname "$0")" && pwd)/install.sh"
# Sourcing install.sh gives the tests its sha256_of and expected_sha256 (it doesn't run main).
# shellcheck source=install.sh
. "$INSTALL_SH"
set +e
SANDBOX="$(mktemp -d)"
trap 'rm -rf "$SANDBOX"' EXIT

case "$(uname -s)-$(uname -m)" in
    Darwin-arm64|Darwin-aarch64) ASSET="graphmind-cli-macos-arm64" ;;
    Darwin-x86_64)               ASSET="graphmind-cli-macos-x64" ;;
    Linux-x86_64|Linux-amd64)    ASSET="graphmind-cli-linux-x64" ;;
    *)
        echo "install.sh has no prebuilt binary for this platform: $(uname -s)-$(uname -m)" >&2
        [ -n "${CI:-}" ] && exit 1
        echo "skipped" >&2
        exit 0 ;;
esac

hex64() { printf '%64s' '' | tr ' ' "$1"; }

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
        good)     printf '%s  %s\n%s  other-asset\n' "$hash" "$ASSET" "$(hex64 0)" > "$dir/SHA256SUMS" ;;
        bad)      printf '%s  %s\n' "$(hex64 a)" "$ASSET" > "$dir/SHA256SUMS" ;;
        unlisted) printf '%s  other-asset\n' "$hash" > "$dir/SHA256SUMS" ;;
        twice)    printf '%s  %s\n%s  %s\n' "$hash" "$ASSET" "$hash" "$ASSET" > "$dir/SHA256SUMS" ;;
        malformed) printf '%s  %s\nnot a checksum line\n' "$hash" "$ASSET" > "$dir/SHA256SUMS" ;;
        upper)    printf '%s  %s\n' "$(printf '%s' "$hash" | tr 'a-f' 'A-F')" "$ASSET" > "$dir/SHA256SUMS" ;;
        binary)   printf '%s *%s\n' "$hash" "$ASSET" > "$dir/SHA256SUMS" ;;
        crlf)     printf '%s  %s\r\n' "$hash" "$ASSET" > "$dir/SHA256SUMS" ;;
        missing)  ;;
    esac
}

# run TAG: runs install.sh for TAG in a fresh HOME; sets OUT, CODE and BIN.
run() {
    local home="$SANDBOX/home-$1"
    mkdir -p "$home"
    BIN="$home/bin/graphmind"
    OUT="$(HOME="$home" GRAPHMIND_INSTALL_DIR="$home/bin" GRAPHMIND_RELEASE_BASE="file://$SANDBOX/releases" \
        "$BASH" "$INSTALL_SH" "$1" 2>&1)"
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
release v9.9.7 upper
release v9.9.8 binary
release v9.9.9 crlf

run v9.9.1
if [ "$CODE" -eq 0 ] && [ "$("$BIN" 2>/dev/null)" = "graphmind 9.9.1" ]; then
    ok "v9.9.1 with a matching checksum is installed"
else
    ko "v9.9.1 with a matching checksum should be installed (exit $CODE)" "$OUT"
fi

for t in v9.9.7 v9.9.8 v9.9.9; do
    run "$t"
    if [ "$CODE" -eq 0 ] && [ -x "$BIN" ]; then ok "$t (upper-case hash, binary marker, CRLF) is installed"; else ko "$t should be installed (exit $CODE)" "$OUT"; fi
done

refused v9.9.2 "Checksum mismatch for $ASSET: expected $(hex64 a), got"

# A refused release leaves an already installed binary as it is.
home="$SANDBOX/home-v9.9.2"; mkdir -p "$home/bin"; printf 'old\n' > "$home/bin/graphmind"
run v9.9.2
if [ "$CODE" -ne 0 ] && [ "$(cat "$home/bin/graphmind")" = "old" ]; then ok "a refused release keeps the installed binary"; else ko "a refused release should keep the installed binary" "$OUT"; fi

refused v9.9.3 "Could not download SHA256SUMS"
refused v9.9.4 "$ASSET is not listed in the release's SHA256SUMS"
refused v9.9.5 "$ASSET is listed twice in the release's SHA256SUMS"
refused v9.9.6 "Malformed line in the release's SHA256SUMS"

# expected_sha256 on its own: NAME FILE-CONTENT EXPECTED, where EXPECTED is the lowercase hash
# printed on success, or "FAIL:<fragment>" for a failure whose message contains the fragment.
sums() {
    local name="$1" content="$2" want="$3" f="$SANDBOX/sums-$1" out code
    printf "$content" > "$f"
    out="$(expected_sha256 "$f" "$ASSET")"; code=$?
    case "$want" in
        FAIL:*) if [ "$code" -eq 1 ] && [[ "$out" == *"${want#FAIL:}"* ]]; then ok "expected_sha256: $name"; else ko "expected_sha256: $name (exit $code)" "$out"; fi ;;
        *)      if [ "$code" -eq 0 ] && [ "$out" = "$want" ]; then ok "expected_sha256: $name"; else ko "expected_sha256: $name (exit $code)" "$out"; fi ;;
    esac
}

a="$(hex64 a)"; A="$(hex64 A)"; z="$(hex64 0)"
sums "valid" "$a  $ASSET\n$z  other\n" "$a"
sums "CRLF" "$a  $ASSET\r\n" "$a"
sums "upper-case hash is lowercased" "$A  $ASSET\n" "$a"
sums "binary marker" "$a *$ASSET\n" "$a"
sums "no trailing newline" "$a  $ASSET" "$a"
sums "duplicate" "$a  $ASSET\n$z  $ASSET\n" "FAIL:$ASSET is listed twice"
sums "malformed line" "$a  $ASSET\nnot a checksum line\n" "FAIL:Malformed line"
sums "short hash" "abc  $ASSET\n" "FAIL:Malformed line"
sums "unlisted" "$a  other\n" "FAIL:$ASSET is not listed"

# curl | bash: BASH_SOURCE is empty, main must still run.
home="$SANDBOX/home-pipe"; mkdir -p "$home"
OUT="$(cat "$INSTALL_SH" | HOME="$home" GRAPHMIND_INSTALL_DIR="$home/bin" GRAPHMIND_RELEASE_BASE="file://$SANDBOX/releases" \
    "$BASH" -s -- v9.9.1 2>&1)"; CODE=$?
if [ "$CODE" -eq 0 ] && [ "$("$home/bin/graphmind" 2>/dev/null)" = "graphmind 9.9.1" ]; then
    ok "cat install.sh | bash installs"
else
    ko "cat install.sh | bash should install (exit $CODE)" "$OUT"
fi

# Without GRAPHMIND_RELEASE_BASE: a fake curl (and a gh that isn't authenticated) serves the
# release and records its arguments, which must enforce https.
fake="$SANDBOX/fakebin"; mkdir -p "$fake"
printf '#!/bin/sh\nexit 1\n' > "$fake/gh"
cat > "$fake/curl" <<'FAKE'
#!/bin/sh
echo "$*" >> "$FAKE_CURL_LOG"
dest="" url=""
while [ $# -gt 0 ]; do
    case "$1" in
        -o) dest="$2"; shift 2 ;;
        -H|--proto|--proto-redir) shift 2 ;;
        -*) shift ;;
        *) url="$1"; shift ;;
    esac
done
case "$url" in
    https://github.com/aouicher/graphmind/releases/download/*) cp "$FAKE_RELEASES/${url#https://github.com/aouicher/graphmind/releases/download/}" "$dest" ;;
    *) exit 22 ;;
esac
FAKE
chmod +x "$fake/gh" "$fake/curl"
home="$SANDBOX/home-https"; mkdir -p "$home"; log="$SANDBOX/curl.log"; : > "$log"
OUT="$(env -u GITHUB_TOKEN -u GRAPHMIND_RELEASE_BASE PATH="$fake:$PATH" FAKE_CURL_LOG="$log" FAKE_RELEASES="$SANDBOX/releases" \
    HOME="$home" GRAPHMIND_INSTALL_DIR="$home/bin" "$BASH" "$INSTALL_SH" v9.9.1 2>&1)"; CODE=$?
calls="$(wc -l < "$log" | tr -d ' ')"
weak="$(grep -v -e '--proto =https' -e '--proto-redir =https' -e '--tlsv1.2' "$log" | wc -l | tr -d ' ')"
if [ "$CODE" -eq 0 ] && [ "$("$home/bin/graphmind" 2>/dev/null)" = "graphmind 9.9.1" ] && [ "$calls" -ge 2 ] && [ "$weak" -eq 0 ]; then
    ok "without the override, every curl call enforces https and TLS 1.2 ($calls calls)"
else
    ko "without the override, curl should get --proto =https --proto-redir =https --tlsv1.2 on all calls (exit $CODE, calls $calls, without flags $weak)" "$OUT
$(cat "$log")"
fi

printf '%d passed, %d failed\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
