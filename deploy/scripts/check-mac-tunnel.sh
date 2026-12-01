#!/usr/bin/env bash
set -euo pipefail
echo "=== Mac frpc listener ==="
lsof -nP -iTCP:17777 -sTCP:LISTEN || echo "NOT LISTENING on 17777"
echo "=== WinBridge health ==="
winbridge health
echo "=== WinBridge GPU ==="
winbridge gpu
