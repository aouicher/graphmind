#!/usr/bin/env bash
set -euo pipefail

REPO="aouicher/graphmind"
# Base URL of the release downloads, one directory per tag. Overridable for tests (e.g. a
# file:// URL to a local fake release); with an override, neither gh nor a GitHub token is used.
RELEASE_BASE="${GRAPHMIND_RELEASE_BASE:-https://github.com/${REPO}/releases/download}"
# GRAPHMIND_RELEASE_BASE points the download at another place (the tests use file:// URLs).
# The binary and its SHA256SUMS then come from the same place, so the checksum only guards
# against a corrupted download.
CURL_TLS=()
if [ -z "${GRAPHMIND_RELEASE_BASE:-}" ]; then
    CURL_TLS=(--proto '=https' --proto-redir '=https' --tlsv1.2)
fi
INSTALL_DIR="${GRAPHMIND_INSTALL_DIR:-$HOME/.local/bin}"
BINARY="graphmind"

info()  { printf '\033[1;34m%s\033[0m\n' "$*"; }
warn()  { printf '\033[1;33mwarning:\033[0m %s\n' "$*" >&2; }
error() { printf '\033[1;31merror:\033[0m %s\n' "$*" >&2; exit 1; }

detect_platform() {
    local os arch
    os="$(uname -s)"
    arch="$(uname -m)"

    case "$os" in
        Darwin) os="apple-darwin" ;;
        Linux)  os="unknown-linux-gnu" ;;
        *)      error "Unsupported OS: $os" ;;
    esac

    case "$arch" in
        x86_64|amd64)  arch="x86_64" ;;
        arm64|aarch64) arch="aarch64" ;;
        *)             error "Unsupported architecture: $arch" ;;
    esac

    echo "${arch}-${os}"
}

auth_header() {
    if [ -n "${GITHUB_TOKEN:-}" ]; then
        echo "Authorization: token ${GITHUB_TOKEN}"
    elif command -v gh &>/dev/null && gh auth status &>/dev/null; then
        echo "Authorization: token $(gh auth token)"
    else
        echo ""
    fi
}

get_latest_version() {
    local header
    header="$(auth_header)"

    if command -v gh &>/dev/null && gh auth status &>/dev/null; then
        gh release view --repo "${REPO}" --json tagName --jq '.tagName' 2>/dev/null && return
    fi

    local url="https://api.github.com/repos/${REPO}/releases/latest"
    if command -v curl &>/dev/null; then
        if [ -n "$header" ]; then
            curl -fsSL ${CURL_TLS[@]+"${CURL_TLS[@]}"} -H "$header" "$url" | grep '"tag_name"' | head -1 | sed 's/.*"tag_name": *"//;s/".*//'
        else
            curl -fsSL ${CURL_TLS[@]+"${CURL_TLS[@]}"} "$url" | grep '"tag_name"' | head -1 | sed 's/.*"tag_name": *"//;s/".*//'
        fi
    elif command -v wget &>/dev/null; then
        wget -qO- "$url" | grep '"tag_name"' | head -1 | sed 's/.*"tag_name": *"//;s/".*//'
    else
        error "curl or wget required"
    fi
}

download() {
    local url="$1" dest="$2" header=""
    [ -z "${GRAPHMIND_RELEASE_BASE:-}" ] && header="$(auth_header)"

    if [ -z "${GRAPHMIND_RELEASE_BASE:-}" ] && command -v gh &>/dev/null && gh auth status &>/dev/null; then
        local version_tag asset_name
        asset_name="$(basename "$url")"
        version_tag="$(echo "$url" | sed 's|.*/download/\([^/]*\)/.*|\1|')"
        if gh release download "$version_tag" --repo "${REPO}" -p "$asset_name" -D "$(dirname "$dest")" --clobber 2>/dev/null; then
            [ "$(dirname "$dest")/$asset_name" = "$dest" ] || mv "$(dirname "$dest")/$asset_name" "$dest"
            return 0
        fi
    fi

    if command -v curl &>/dev/null; then
        if [ -n "$header" ]; then
            curl -fsSL ${CURL_TLS[@]+"${CURL_TLS[@]}"} -H "$header" -H "Accept: application/octet-stream" -o "$dest" "$url"
        else
            curl -fsSL ${CURL_TLS[@]+"${CURL_TLS[@]}"} -o "$dest" "$url"
        fi
    else
        wget -qO "$dest" "$url"
    fi
}

configure_path() {
    local dir="$1"
    local export_line="export PATH=\"${dir}:\$PATH\""
    local updated=() skipped=()

    # zshenv: always ensure (loaded even in non-interactive shells — needed for MCP)
    # zshrc/bashrc: only if the file already exists
    local profiles=(".zshenv" ".zshrc" ".bashrc")
    for profile in "${profiles[@]}"; do
        local profile_path="$HOME/$profile"
        [ ! -f "$profile_path" ] && [ "$profile" != ".zshenv" ] && continue
        # A profile this script can't read or write is left as it is.
        if [ -e "$profile_path" ] && { [ ! -r "$profile_path" ] || [ ! -w "$profile_path" ]; }; then
            skipped+=("$profile")
            continue
        fi
        if grep -qF "$dir" "$profile_path" 2>/dev/null; then
            continue
        fi
        if ! printf '\n%s\n' "$export_line" >> "$profile_path" 2>/dev/null; then
            skipped+=("$profile")
            continue
        fi
        updated+=("$profile")
    done

    if [ ${#skipped[@]} -gt 0 ]; then
        for profile in "${skipped[@]}"; do
            warn "~/${profile} can't be read or written; left as it is."
        done
        warn "Add this line to your shell profile yourself: ${export_line}"
    fi

    if [ ${#updated[@]} -gt 0 ]; then
        info "PATH added to: ${updated[*]}"
        echo "  Restart your shell or run: source ~/${updated[0]}"
    elif [ ${#skipped[@]} -eq 0 ]; then
        info "PATH already configured"
    fi
}

sha256_of() {
    if command -v sha256sum &>/dev/null; then
        sha256sum "$1" | cut -d' ' -f1
    else
        shasum -a 256 "$1" | cut -d' ' -f1
    fi
}

# Prints the SHA-256 that the SHA256SUMS file $1 (sha256sum format) lists for asset $2, in
# lowercase. Fails on a malformed line, on a name listed twice, and when $2 isn't listed.
# Prints the checksum SHA256SUMS lists for ASSET and returns 0; on failure prints the reason
# (no error prefix) and returns 1. Same rules as releases.rs (expected_sha256): keep them in sync.
expected_sha256() {
    local sums="$1" asset="$2" line hash name expected="" names=$'\n'
    while IFS= read -r line || [ -n "$line" ]; do
        line="${line%$'\r'}"
        [ -z "$line" ] && continue
        if [[ "$line" == *"  "* ]]; then
            hash="${line%%"  "*}" name="${line#*"  "}"
        elif [[ "$line" == *" *"* ]]; then
            hash="${line%%" *"*}" name="${line#*" *"}"
        else
            hash="" name=""
        fi
        if ! [[ "$hash" =~ ^[[:xdigit:]]{64}$ ]] || [ -z "$name" ]; then
            echo "Malformed line in the release's SHA256SUMS: \"${line}\""
            return 1
        fi
        if [[ "$names" == *$'\n'"$name"$'\n'* ]]; then
            echo "${name} is listed twice in the release's SHA256SUMS"
            return 1
        fi
        names+="${name}"$'\n'
        [ "$name" = "$asset" ] && expected="$(printf '%s' "$hash" | tr 'A-F' 'a-f')"
    done < "$sums"
    if [ -z "$expected" ]; then
        echo "${asset} is not listed in the release's SHA256SUMS"
        return 1
    fi
    echo "$expected"
}

TMP_DIR=""
cleanup() { [ -n "$TMP_DIR" ] && rm -rf "$TMP_DIR"; }

main() {
    local platform version asset_name download_url expected actual

    platform="$(detect_platform)"
    info "Detected platform: ${platform}"

    if [ -n "${1:-}" ]; then
        version="$1"
    else
        info "Fetching latest version..."
        version="$(get_latest_version)"
    fi

    [ -z "$version" ] && error "Could not determine latest version. Check https://github.com/${REPO}/releases"

    info "Installing graphmind ${version}"

    case "$platform" in
        aarch64-apple-darwin)     asset_name="graphmind-cli-macos-arm64" ;;
        x86_64-apple-darwin)      asset_name="graphmind-cli-macos-x64" ;;
        x86_64-unknown-linux-gnu) asset_name="graphmind-cli-linux-x64" ;;
        *) error "No prebuilt binary for platform: $platform" ;;
    esac
    download_url="${RELEASE_BASE}/${version}/${asset_name}"

    command -v sha256sum &>/dev/null || command -v shasum &>/dev/null \
        || error "sha256sum or shasum is required to verify the download"

    [ -n "${GRAPHMIND_RELEASE_BASE:-}" ] && warn "GRAPHMIND_RELEASE_BASE is set: downloading from ${RELEASE_BASE}; the checksum only guards against corruption"

    TMP_DIR="$(mktemp -d)"
    trap cleanup EXIT

    # SHA256SUMS first: a release published without it fails before the binary is downloaded.
    download "${RELEASE_BASE}/${version}/SHA256SUMS" "${TMP_DIR}/SHA256SUMS" \
        || error "Could not download SHA256SUMS for ${version}. Releases up to 0.3.10 have none: install a later release or build from source"

    info "Downloading ${download_url}"
    download "$download_url" "${TMP_DIR}/${BINARY}" || error "Download failed. Check that release ${version} has a binary for ${platform}"

    expected="$(expected_sha256 "${TMP_DIR}/SHA256SUMS" "$asset_name")" || error "$expected"
    actual="$(sha256_of "${TMP_DIR}/${BINARY}")"
    [ "$actual" = "$expected" ] || error "Checksum mismatch for ${asset_name}: expected ${expected}, got ${actual}"
    info "Checksum verified against SHA256SUMS"

    chmod +x "${TMP_DIR}/${BINARY}"

    mkdir -p "$INSTALL_DIR"
    mv "${TMP_DIR}/${BINARY}" "${INSTALL_DIR}/${BINARY}"

    info "Installed to ${INSTALL_DIR}/${BINARY}"

    configure_path "$INSTALL_DIR"

    echo ""
    info "Done! Run 'graphmind setup' to complete configuration, then 'graphmind --help' to get started."
}

main "$@"
