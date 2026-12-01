#!/usr/bin/env bash
set -euo pipefail
# One-command release upgrade for Mac + Windows WinBridge (reads local ~/.config/winbridge/.secrets & .admin.env; zero secrets in repo)

REPO_ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
CFG_DIR="$HOME/.config/winbridge"
source "$CFG_DIR/.secrets"
source "$CFG_DIR/.admin.env"

echo "=== [1/4] Running workspace unit tests & building Mac winbridge ==="
cd "$REPO_ROOT"
cargo test --workspace
cargo build --release -p winbridge-cli
rm -f "$HOME/.local/bin/winbridge"
cp "$REPO_ROOT/target/release/winbridge" "$HOME/.local/bin/winbridge"
chmod 755 "$HOME/.local/bin/winbridge"
codesign --force --sign - "$HOME/.local/bin/winbridge" 2>/dev/null || true

echo "=== [2/4] Syncing source to Windows over STCP SSH (${ADMIN_SSH_PORT}) ==="
TMP_TAR="$(mktemp /tmp/winbridge-upgrade-XXXXXX.tar.gz)"
trap 'rm -f "$TMP_TAR"' EXIT
tar --exclude='./target' --exclude='./.git' -czf "$TMP_TAR" -C "$REPO_ROOT" crates Cargo.toml deploy
scp -q -P "$ADMIN_SSH_PORT" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
  "$TMP_TAR" "${ADMIN_SSH_USER}@${ADMIN_SSH_HOST}:F:/dev/winbridge-src/upgrade.tar.gz"

echo "=== [3/4] Building Windows winbridge-agent.exe & refreshing zero-window watchdog ==="
LAN_LINE=""
if [ -n "${WIN_LAN_BIND:-}" ]; then
  LAN_LINE="lan_bind_addr = \"${WIN_LAN_BIND}\""
fi

AGENT_TOML=$(cat <<EOF
bind_addr = "127.0.0.1:17777"
${LAN_LINE}
auth_token = "${AGENT_TOKEN}"
node_alias = "win-gpu"
allowed_roots = ["D:\\\\", "F:\\\\"]
wsl_default_distro = "Ubuntu-22.04"
android_sdk_path = "F:\\\\Android_Local\\\\Sdk"
android_user_home = "F:\\\\DevCaches\\\\dot-android"
apk_cache_dir = "F:\\\\dev\\\\.winbridge-cache\\\\apks"
EOF
)
AGENT_B64=$(printf '%s' "$AGENT_TOML" | base64)

PS_CMD=$(cat <<EOF | iconv -t UTF-16LE | base64
\$ErrorActionPreference = "Stop"
Remove-Item Env:HTTP_PROXY, Env:HTTPS_PROXY, Env:ALL_PROXY, Env:http_proxy, Env:https_proxy, Env:all_proxy, Env:CARGO_HTTP_PROXY -ErrorAction SilentlyContinue
\$env:NO_PROXY = "*"
\$env:CARGO_TARGET_DIR = "F:\dev\winbridge-src\target"
Set-Location F:\dev\winbridge-src
tar -xzf upgrade.tar.gz
Remove-Item -Force upgrade.tar.gz
cargo build --release -p winbridge-agent
Get-Process -Name "winbridge-agent" -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500
Copy-Item "F:\dev\winbridge-src\target\release\winbridge-agent.exe" "F:\dev\winbridge\winbridge-agent.exe" -Force
\$cfgDir = Join-Path \$env:APPDATA "winbridge"
[IO.File]::WriteAllBytes((Join-Path \$cfgDir "agent.toml"), [Convert]::FromBase64String("${AGENT_B64}"))
& "F:\dev\winbridge-src\deploy\scripts\install-win-services.ps1"
EOF
)
ssh -p "$ADMIN_SSH_PORT" -o ConnectTimeout=10 -o ServerAliveInterval=15 -o ServerAliveCountMax=6 -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
  "${ADMIN_SSH_USER}@${ADMIN_SSH_HOST}" "powershell -NoProfile -EncodedCommand ${PS_CMD}" 2>&1 | grep -v "^Warning:" | grep -v "^<Objs" | grep -v "^#< CLIXML" || true

echo "=== [4/4] Waiting 6s for silent watchdog & verifying v0.2.0 health ==="
sleep 6
"$HOME/.local/bin/winbridge" health
