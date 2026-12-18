#!/bin/bash
#
# QIDI Code installer (enterprise channel) — installs the `qidi` CLI from GitHub Releases.
# Releases: https://github.com/qidiai/qidicode/releases
#
# Standalone installer for the enterprise channel. This is intentionally a full
# copy of the install logic (not a wrapper around install.sh) so that changes to
# the stable installer cannot accidentally break enterprise deployments.
#
# Enterprise auth: QIDI_DEPLOYMENT_KEY (optional — when unset the CLI is still
# installed from GitHub Releases, but managed_config / requirements are not
# fetched and the enterprise configuration is left unapplied).
# Env: QIDI_DEPLOYMENT_KEY, QIDI_BIN_DIR, QIDI_PROXY_URL, QIDI_CHANNEL (stable|alpha)
#
# Usage:
#   bash install-enterprise.sh                  # latest release
#   bash install-enterprise.sh 0.2.0            # specific version
#   QIDI_DEPLOYMENT_KEY=<key> bash install-enterprise.sh
#
# Windows: run under Git for Windows / MSYS2 Bash (same curl | bash flow); WSL
# uses the Linux binary.

set -e

TARGET="$1"

if [[ -n "$TARGET" ]] && [[ ! "$TARGET" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[A-Za-z0-9._]+)?$ ]]; then
    echo "Invalid version format: $TARGET (expected X.Y.Z or X.Y.Z-suffix)" >&2
    exit 1
fi

CHANNEL="${QIDI_CHANNEL:-stable}"
case "$CHANNEL" in
    stable|alpha) ;;
    *) echo "Unsupported channel: $CHANNEL (expected stable or alpha)" >&2; exit 1 ;;
esac

DOWNLOADER=""
if command -v curl >/dev/null 2>&1; then
    DOWNLOADER="curl"
elif command -v wget >/dev/null 2>&1; then
    DOWNLOADER="wget"
else
    echo "Either curl or wget is required but neither is installed" >&2
    exit 1
fi

download_file() {
    local url="$1" output="$2"
    if [ "$DOWNLOADER" = "curl" ]; then
        if [ -n "$output" ]; then
            curl -fsSL -o "$output" "$url"
        else
            curl -fsSL "$url"
        fi
    else
        if [ -n "$output" ]; then
            wget -q -O "$output" "$url"
        else
            wget -q -O - "$url"
        fi
    fi
}

# Parallel byte-range download. Falls back to single-connection download_file
# whenever HEAD lacks Content-Length, the file is small (<16 MiB), curl is
# unavailable, or any chunk fetch / concat fails.
download_file_parallel() {
    local url="$1" output="$2"
    if [ "$DOWNLOADER" != "curl" ]; then
        download_file "$url" "$output"
        return
    fi
    local size
    size=$(curl -fsSL --head "$url" 2>/dev/null | awk -F'[: \r\n]+' 'tolower($1)=="content-length"{print $2; exit}')
    if [ -z "$size" ] || ! [ "$size" -ge 16777216 ] 2>/dev/null; then
        download_file "$url" "$output"
        return
    fi
    local n=8
    local chunk_size=$(( (size + n - 1) / n ))
    local tmpdir
    tmpdir=$(mktemp -d 2>/dev/null) || { download_file "$url" "$output"; return; }
    local pids=() i start end
    for i in $(seq 0 $((n - 1))); do
        start=$((i * chunk_size))
        end=$((start + chunk_size - 1))
        [ $end -ge $size ] && end=$((size - 1))
        curl -fsSL -r "${start}-${end}" -o "${tmpdir}/$(printf 'chunk.%03d' "$i")" "$url" &
        pids+=($!)
    done
    local all_ok=true pid
    for pid in "${pids[@]}"; do
        wait "$pid" || all_ok=false
    done
    if [ "$all_ok" = true ] && cat "${tmpdir}"/chunk.* > "$output" 2>/dev/null; then
        rm -rf "$tmpdir"
        return 0
    fi
    rm -rf "$tmpdir"
    download_file "$url" "$output"
}

# Return 0 if a HEAD request for the URL gets HTTP 404.
is_not_found() {
    local url="$1" code
    if [ "$DOWNLOADER" = "curl" ]; then
        code=$(curl -o /dev/null -sSL -w '%{http_code}' --head "$url" 2>/dev/null) || true
    else
        code=$(wget --server-response --spider "$url" 2>&1 | awk '/HTTP\//{print $2}' | tail -1) || true
    fi
    [ "$code" = "404" ]
}

extract_tag_names() {
    printf '%s' "$1" | grep -oE '"tag_name"[[:space:]]*:[[:space:]]*"[^"]+"' 2>/dev/null \
        | sed -E 's/.*"([^"]+)"$/\1/' || true
}

sha256_file() {
    local file="$1"
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$file" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$file" | awk '{print $1}'
    elif command -v openssl >/dev/null 2>&1; then
        openssl dgst -sha256 "$file" | awk '{print $NF}'
    else
        return 1
    fi
}

# JSON field extractor: extract a top-level string value and unescape JSON sequences.
json_get() {
    local json="$1" field="$2"
    printf '%s' "$json" | awk -v field="$field" '
    { buf = buf $0 sprintf("%c", 10) }
    END {
        BS = sprintf("%c", 92)
        Q = sprintf("%c", 34)
        LF = sprintf("%c", 10)
        TAB = sprintf("%c", 9)
        CR = sprintf("%c", 13)
        key = Q field Q
        p = index(buf, key)
        if (p == 0) exit
        s = substr(buf, p + length(key))
        sub(/^[[:space:]]*:[[:space:]]*/, "", s)
        if (substr(s, 1, 1) != Q) exit
        s = substr(s, 2)
        out = ""
        n = length(s)
        for (i = 1; i <= n; i++) {
            c = substr(s, i, 1)
            if (c == BS) {
                if (i == n) break
                d = substr(s, ++i, 1)
                if (d == "n") out = out LF
                else if (d == "t") out = out TAB
                else if (d == "r") out = out CR
                else out = out d
            } else if (c == Q) {
                break
            } else {
                out = out c
            }
        }
        printf "%s", out
    }'
}

# Resolve auth: QIDI_DEPLOYMENT_KEY only (no legacy token files are read).
AUTH_SOURCE=""
if [ -n "$QIDI_DEPLOYMENT_KEY" ]; then
    AUTH_SOURCE="deployment key"
    echo "Auth: using deployment key." >&2
fi

case "$(uname -s)" in
    Darwin) os="macos" ;;
    Linux)  os="linux" ;;
    # Git for Windows / MSYS2 / Cygwin host — native Windows builds
    MINGW* | MSYS* | CYGWIN*) os="windows" ;;
    *)      echo "Unsupported OS: $(uname -s)" >&2; exit 1 ;;
esac

case "$(uname -m)" in
    x86_64|amd64|AMD64) arch="x86_64" ;;
    arm64|aarch64|ARM64) arch="aarch64" ;;
    *)                    echo "Unsupported architecture: $(uname -m)" >&2; exit 1 ;;
esac

GITHUB_API_BASE="https://api.github.com/repos/qidiai/qidicode"
QIDI_DIR="$HOME/.qidi"
DOWNLOAD_DIR="$QIDI_DIR/downloads"
BIN_DIR="${QIDI_BIN_DIR:-$QIDI_DIR/bin}"
mkdir -p "$DOWNLOAD_DIR" "$BIN_DIR"

platform="${os}-${arch}"

if [ -n "$TARGET" ]; then
    version="$TARGET"
    release_tag="v${version}"
else
    echo "Fetching latest ${CHANNEL} version from GitHub..." >&2
    if [ "$CHANNEL" = "alpha" ]; then
        api_url="${GITHUB_API_BASE}/releases?per_page=30"
        api_body=$(download_file "$api_url" 2>/dev/null) || api_body=""
        release_tag=$(extract_tag_names "$api_body" | grep -- '-' | head -n1) || true
    else
        api_url="${GITHUB_API_BASE}/releases/latest"
        api_body=$(download_file "$api_url" 2>/dev/null) || api_body=""
        release_tag=$(extract_tag_names "$api_body" | head -n1) || true
    fi
    if [ -z "$release_tag" ]; then
        echo "Error: failed to resolve latest ${CHANNEL} release tag from GitHub API (${api_url})." >&2
        exit 1
    fi
    version="${release_tag#v}"
fi

if [[ ! "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[A-Za-z0-9._]+)?$ ]]; then
    echo "Invalid version format: $version (expected X.Y.Z or X.Y.Z-suffix)" >&2
    exit 1
fi

release_base="https://github.com/qidiai/qidicode/releases/download/${release_tag}"
asset_name="qidi-${version}-${platform}"
if [ "$os" = "windows" ]; then
    asset_name="${asset_name}.exe"
fi
artifact_url="${release_base}/${asset_name}"
binary_path="${DOWNLOAD_DIR}/${asset_name}"

if [ -n "$AUTH_SOURCE" ]; then
    echo "Installing QIDI Code $version ($platform, $AUTH_SOURCE)..." >&2
else
    echo "Installing QIDI Code $version ($platform)..." >&2
fi

binary_tmp="${binary_path}.tmp.$$"
rm -f "$binary_tmp" 2>/dev/null || true

echo "  Downloading ${asset_name}..." >&2
if ! download_file_parallel "$artifact_url" "$binary_tmp"; then
    rm -f "$binary_tmp"
    if is_not_found "$artifact_url"; then
        echo "Error: QIDI Code is not yet available for your system ($platform)." >&2
    else
        echo "Error: binary download failed from ${artifact_url}" >&2
    fi
    exit 1
fi

# Verify SHA256SUMS when the release publishes it. If it is absent (or does
# not list this asset), report that explicitly instead of pretending the
# artifact was checksum-verified; Ed25519 verification happens in `qidi update`.
sums_file="${DOWNLOAD_DIR}/SHA256SUMS.tmp.$$"
if download_file "${release_base}/SHA256SUMS" "$sums_file" 2>/dev/null; then
    expected_hash=$(awk -v name="$asset_name" '{ f=$2; sub(/^\*/, "", f); if (f==name) { print tolower($1); exit } }' "$sums_file" | tr -d '\r')
    if [ -n "$expected_hash" ]; then
        actual_hash=$(sha256_file "$binary_tmp" 2>/dev/null) || actual_hash=""
        if [ -z "$actual_hash" ]; then
            echo "Warning: no SHA-256 tool available; skipped checksum verification (release signature is verified by qidi update)." >&2
        elif [ "$actual_hash" != "$expected_hash" ]; then
            rm -f "$binary_tmp" "$sums_file"
            echo "Error: SHA256 mismatch for ${asset_name} (expected ${expected_hash}, got ${actual_hash}); keeping the existing install." >&2
            exit 1
        else
            echo "  Verified SHA256SUMS for ${asset_name}." >&2
        fi
    else
        echo "Warning: ${asset_name} not listed in SHA256SUMS; skipped checksum verification (release signature is verified by qidi update)." >&2
    fi
else
    echo "Warning: SHA256SUMS not available from release ${release_tag}; skipped checksum verification (release signature is verified by qidi update)." >&2
fi
rm -f "$sums_file" 2>/dev/null || true

if [ "$os" = "windows" ]; then
    mv -f "$binary_tmp" "$binary_path"
    # Symlinks require Developer Mode on Windows; copy instead.
    # If the exe is locked by a running process, rename it aside then retry.
    dest="$BIN_DIR/qidi.exe"
    rm -f "$dest.old" 2>/dev/null || true  # stale backup from prior update
    if ! cp -f "$binary_path" "$dest" 2>/dev/null; then
        mv -f "$dest" "$dest.old" 2>/dev/null || true
        if ! cp -f "$binary_path" "$dest" 2>/dev/null; then
            # Rollback: restore the old binary so the install isn't broken.
            mv -f "$dest.old" "$dest" 2>/dev/null || true
            echo "Error: failed to install qidi.exe" >&2
            exit 1
        fi
    fi
    echo "  Binary installed to $dest." >&2
else
    chmod +x "$binary_tmp"
    if ! "$binary_tmp" --version </dev/null >/dev/null 2>&1; then
        echo "Error: downloaded qidi failed to run; keeping the existing install." >&2
        rm -f "$binary_tmp"
        exit 1
    fi
    mv -f "$binary_tmp" "$binary_path"
    # Use relative symlinks when BIN_DIR and DOWNLOAD_DIR share a parent
    # (default layout: ~/.qidi/bin and ~/.qidi/downloads are siblings).
    # Relative symlinks survive Docker bind-mounts with a different $HOME.
    if [ "$(dirname "$BIN_DIR")" = "$(dirname "$DOWNLOAD_DIR")" ]; then
        link_target="../$(basename "$DOWNLOAD_DIR")/$(basename "$binary_path")"
    else
        link_target="$binary_path"
    fi
    ln -sf "$link_target" "$BIN_DIR/qidi"
    echo "  Binary linked to $BIN_DIR/qidi." >&2
fi

# Generate shell completions (best-effort)
qidi_bin="$BIN_DIR/qidi"
if [ "$os" = "windows" ]; then qidi_bin="$BIN_DIR/qidi.exe"; fi
mkdir -p "$HOME/.qidi/completions/bash" "$HOME/.qidi/completions/zsh"
"$qidi_bin" completions bash > "$HOME/.qidi/completions/bash/qidi.bash" 2>/dev/null || true
"$qidi_bin" completions zsh  > "$HOME/.qidi/completions/zsh/_qidi"     2>/dev/null || true
# Fish: write to the auto-loaded completions dir so it works immediately
if mkdir -p "$HOME/.config/fish/completions" 2>/dev/null; then
    "$qidi_bin" completions fish > "$HOME/.config/fish/completions/qidi.fish" 2>/dev/null || true
fi

# Persist installer source and channel to config
CONFIG_FILE="$HOME/.qidi/config.toml"
CLI_BLOCK='installer = "gh-release"\nchannel = "enterprise"'
if [ ! -f "$CONFIG_FILE" ]; then
    printf '[cli]\n%b\n' "$CLI_BLOCK" > "$CONFIG_FILE"
elif grep -q '^\[cli\]' "$CONFIG_FILE"; then
    tmp="$CONFIG_FILE.tmp.$$"
    awk -v block="$CLI_BLOCK" '
        /^\[cli\][[:space:]]*(#.*)?$/ { print; printf "%s\n", block; in_cli=1; next }
        /^\[.*\][[:space:]]*(#.*)?$/  { in_cli=0 }
        in_cli && /^[[:space:]]*(installer|channel)[[:space:]]*=/ { next }
        { print }
    ' "$CONFIG_FILE" > "$tmp" && mv "$tmp" "$CONFIG_FILE"
else
    printf '\n[cli]\n%b\n' "$CLI_BLOCK" >> "$CONFIG_FILE"
fi

# Fetch managed_config.toml + requirements.toml from server (deployment key only).
if [ -n "$QIDI_DEPLOYMENT_KEY" ]; then
    PROXY_URL="${QIDI_PROXY_URL:-https://api.qidiai.ltd/v1}"
    echo "  Fetching deployment config..." >&2
    DEPLOY_RESPONSE=""
    if command -v curl >/dev/null 2>&1; then
        AUTH_HEADER_FILE=$(mktemp 2>/dev/null) || AUTH_HEADER_FILE=""
        if [ -n "$AUTH_HEADER_FILE" ]; then
            chmod 600 "$AUTH_HEADER_FILE" 2>/dev/null || true
            printf 'Authorization: Bearer %s\n' "$QIDI_DEPLOYMENT_KEY" > "$AUTH_HEADER_FILE"
            DEPLOY_RESPONSE=$(curl -sS -f \
                -H "@${AUTH_HEADER_FILE}" \
                "${PROXY_URL}/deployment/config" 2>/dev/null) || DEPLOY_RESPONSE=""
            : > "$AUTH_HEADER_FILE" 2>/dev/null || true
            rm -f "$AUTH_HEADER_FILE"
        fi
    fi
    if [ -z "$DEPLOY_RESPONSE" ]; then
        echo "  Warning: failed to fetch deployment config from ${PROXY_URL}/deployment/config" >&2
    fi
    if [ -n "$DEPLOY_RESPONSE" ]; then
        MANAGED_CONFIG=$(json_get "$DEPLOY_RESPONSE" "managed_config")
        REQUIREMENTS=$(json_get "$DEPLOY_RESPONSE" "requirements")
        if [ -n "$MANAGED_CONFIG" ] && [ "$MANAGED_CONFIG" != "null" ]; then
            printf '%s\n' "$MANAGED_CONFIG" > "$HOME/.qidi/managed_config.toml"
            echo "  Managed config applied." >&2
        else
            rm -f "$HOME/.qidi/managed_config.toml"
        fi
        if [ -n "$REQUIREMENTS" ] && [ "$REQUIREMENTS" != "null" ]; then
            printf '%s\n' "$REQUIREMENTS" > "$HOME/.qidi/requirements.toml"
            echo "  Requirements applied." >&2
        else
            rm -f "$HOME/.qidi/requirements.toml"
        fi
    fi
else
    echo "  No QIDI_DEPLOYMENT_KEY set; enterprise configuration not applied (managed_config/requirements skipped)." >&2
fi

if [ "$os" = "windows" ]; then
    echo "QIDI Code $version installed to $BIN_DIR/qidi.exe" >&2
else
    echo "QIDI Code $version installed to $BIN_DIR/qidi" >&2
fi

path_has_dir() {
    case ":$PATH:" in *":$1:"*) return 0 ;; *) return 1 ;; esac
}

# Try to symlink into a directory already on PATH so qidi works immediately
# without restarting the shell. Candidate dirs in preference order.
SYMLINK_CREATED=""
if [ "$os" != "windows" ] && ! path_has_dir "$BIN_DIR"; then
    for candidate in "$HOME/.local/bin" "/usr/local/bin"; do
        if path_has_dir "$candidate" && [ -d "$candidate" ] && [ -w "$candidate" ]; then
            ln -sf "$BIN_DIR/qidi" "$candidate/qidi"
            SYMLINK_CREATED="$candidate"
            echo "  Symlinked $candidate/qidi -> $BIN_DIR/qidi" >&2
            break
        fi
    done
fi

# Also update shell config so ~/.qidi/bin is on PATH for future sessions
user_shell="$(basename "${SHELL:-}")"
config_file=""

case "$user_shell" in
    bash) config_file="$HOME/.bashrc" ;;
    zsh)  config_file="$HOME/.zshrc" ;;
    fish) config_file="$HOME/.config/fish/config.fish" ;;
esac

if [ -n "$config_file" ]; then
    mkdir -p "$(dirname "$config_file")"

    # Resolve symlinks so tmp+mv rewrites the stow/dotfiles target, not the link.
    if [ -e "$config_file" ] || [ -L "$config_file" ]; then
        _cf="$config_file"
        _depth=0
        while [ -L "$_cf" ] && [ "$_depth" -lt 40 ]; do
            _link="$(readlink "$_cf")" || break
            case "$_link" in
                /*) _cf="$_link" ;;
                *)  _cf="$(cd "$(dirname "$_cf")" && pwd -P)/$_link" ;;
            esac
            _depth=$((_depth + 1))
        done
        # Still a symlink (cycle/cap): leave original path so we never rewrite the link.
        if [ ! -L "$_cf" ]; then
            config_file="$(cd "$(dirname "$_cf")" && pwd -P)/$(basename "$_cf")"
        fi
        unset _cf _link _depth
    fi

    # Build the new installer block
    if [ "$user_shell" = "fish" ]; then
        new_block='# >>> qidi installer >>>
fish_add_path $HOME/.qidi/bin
# <<< qidi installer <<<'
    elif [ "$user_shell" = "zsh" ]; then
        new_block='# >>> qidi installer >>>
export PATH="$HOME/.qidi/bin:$PATH"
fpath=(~/.qidi/completions/zsh $fpath)
autoload -Uz compinit && compinit -C
# <<< qidi installer <<<'
    else
        new_block='# >>> qidi installer >>>
export PATH="$HOME/.qidi/bin:$PATH"
[[ -r "$HOME/.qidi/completions/bash/qidi.bash" ]] && source "$HOME/.qidi/completions/bash/qidi.bash"
# <<< qidi installer <<<'
    fi

    if grep -qs "qidi installer" "$config_file" 2>/dev/null; then
        # Replace existing block in-place (strip old >>> to <<< lines, insert new)
        tmp="$config_file.tmp.$$"
        awk '
            /# >>> qidi installer >>>/ { skip=1; next }
            /# <<< qidi installer <<</ { skip=0; next }
            !skip { print }
        ' "$config_file" > "$tmp" && mv "$tmp" "$config_file"
    else
        [ -f "$config_file" ] && cp "$config_file" "$config_file.bak.$(date +%s)"

        # macOS bash: ensure bash_profile sources bashrc
        if [ "$user_shell" = "bash" ] && [ "$(uname -s)" = "Darwin" ]; then
            if [ -f "$HOME/.bash_profile" ] && ! grep -qs "source ~/.bashrc" "$HOME/.bash_profile"; then
                printf '\n[[ -r ~/.bashrc ]] && source ~/.bashrc\n' >> "$HOME/.bash_profile"
            fi
        fi
    fi

    printf '\n%s\n' "$new_block" >> "$config_file"
    echo "  Updated $BIN_DIR in PATH in $config_file." >&2
fi

echo "" >&2
if path_has_dir "$BIN_DIR" || [ -n "$SYMLINK_CREATED" ]; then
    echo "Run 'qidi' to get started!" >&2
elif [ -n "$config_file" ]; then
    echo "Restart your terminal, then run 'qidi' to get started!" >&2
else
    echo "Add $BIN_DIR to your PATH, then run 'qidi' to get started:" >&2
    echo '  export PATH="$HOME/.qidi/bin:$PATH"' >&2
fi

if [ "$os" = "windows" ]; then
    echo "To use qidi from cmd.exe or PowerShell, add %USERPROFILE%\.qidi\bin to your PATH." >&2
fi
