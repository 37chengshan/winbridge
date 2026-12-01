# WinBridge

[![Rust](https://img.shields.io/badge/Rust-2021-orange.svg)](https://www.rust-lang.org/)
[![MCP](https://img.shields.io/badge/MCP-Stdio%20Server-blue.svg)](https://modelcontextprotocol.io/)
[![License: MIT](https://img.shields.io/badge/License-MIT-green.svg)](LICENSE)

**English** | [简体中文](README_CN.md)

**WinBridge** is a privacy-preserving, decoupled **Rust** CLI & MCP bridge that lets you operate a remote Windows GPU / WSL2 / Android-emulator workstation from macOS (or Linux) — built for both terminal workflows and AI coding agents (**Antigravity**, **Claude Code**, **Codex**, **Cursor**, etc.).

---

## Highlights

- **Single-Binary Architecture**:
  - `winbridge` (Mac/Linux): unified standalone CLI, official Rust **MCP stdio server** (`rmcp`, 28 tools), and extensible plugin runner.
  - `winbridge-agent` (Windows): lightweight native Rust HTTP/WebSocket daemon with zero console window (`no_window`) and silent self-healing Task Scheduler watchdog.
- **Privacy-First by Design (`PrivacyGuard`)**:
  - Mandatory output redaction middleware: replaces exact host/user aliases and strips non-loopback IPv4/IPv6 addresses, MAC addresses, and bearer/secret patterns while preserving software/kernel version strings.
  - Blocks host-probe commands (`ipconfig`, `ipinfo.io`, etc.) and enforces strict Windows root allowlists (`D:\`, `F:\`) + sensitive path denylists (`.ssh`, credential stores, proxy configs).
  - Zero secrets in git — all configs live in `~/.config/winbridge/` (`0600`) and `%APPDATA%\winbridge\`.
- **Dual-Path Transport & Zero Public Ports**:
  - **LAN Direct (~2 ms)**: optional RFC1918 private LAN listener (strictly refuses `0.0.0.0` and public IPs).
  - **Remote Relay**: pairs with `fatedier/frp` v0.72+ in **STCP + forced TLS** mode — neither the relay nor Windows exposes any public service port.
  - Automatic lowest-latency endpoint selection and failover.
- **Remote Android Emulator & GPU Workflows**:
  - Manage official **Android AVD** and **MuMu** emulators, fast-install APKs with **SHA256 dedup + zstd streaming**, bridge remote ADB to Mac `127.0.0.1:15555`, `adb reverse` Mac dev servers, capture screenshots, or open `scrcpy`.
  - Detached background jobs (`pwsh` / `cmd` / `wsl`) that survive Mac sleep/disconnect, plus NVIDIA GPU telemetry (`nvidia-smi`) and read-only disk auditing.
- **Multi-Agent Safe**:
  - Built-in server-side TTL resource locks (`emu:*`, `gpu:0`, `path:*`) and `WINBRIDGE_OWNER` tracking so multiple concurrent agents never stomp on the same emulator or GPU.
- **Extensible Custom Modules**:
  - Drop executable scripts or binaries into `~/.config/winbridge/modules/winbridge-<name>` — automatically discoverable via `winbridge <name>` and MCP `win_module_run`, with outputs sanitized by `PrivacyGuard`.

---

## Architecture

```text
┌──────────────────────────────────────────────────────────┐
│ Mac / Linux Workstation                                  │
│  AI Agents (Antigravity / Claude Code / Codex) / Shell   │
│         │                                                │
│         ▼  (CLI or MCP stdio)                            │
│  winbridge  ──► PrivacyGuard (Redaction & Policy)        │
│         │                                                │
│         ├── Path A (Same LAN, ~2ms): Direct RFC1918      │
│         └── Path B (Remote): frpc STCP Visitor           │
└─────────────────────────────┬────────────────────────────┘
                              │ TLS (Zero public service ports)
                              ▼
                  ┌───────────────────────┐
                  │ Self-hosted frps      │
                  │ (STCP + force TLS)    │
                  └───────────┬───────────┘
                              │ Outbound TLS
┌─────────────────────────────▼────────────────────────────┐
│ Windows Workstation                                      │
│  frpc STCP Server ──► 127.0.0.1:17777 (winbridge-agent)  │
│    ├── Auth (Constant-time Bearer) + Path Sandbox        │
│    ├── FS (Win + WSL2) & zstd Binary Push/Pull           │
│    ├── Exec (pwsh / cmd / wsl) & Detached Jobs           │
│    ├── NVIDIA GPU Telemetry & Read-Only Disk Audit       │
│    ├── Android AVD / MuMu Lifecycle + Fast APK Install   │
│    ├── Loopback-Only WebSocket TCP Tunneling             │
│    └── Multi-Agent TTL Resource Locks                    │
└──────────────────────────────────────────────────────────┘
```

---

## Quick Start

### Prerequisites

- **Both sides**: [Rust toolchain](https://rustup.rs/) (`cargo` 1.78+)
- **Mac (optional, for Android workflows)**: `adb` (`brew install android-platform-tools`) and `scrcpy` (`brew install scrcpy`)
- **Remote access over internet (optional)**: [`fatedier/frp`](https://github.com/fatedier/frp/releases) v0.72+ on your relay VPS, Windows, and Mac

### 1. Generate a Shared Auth Token

Run on Mac/Linux (or any shell with OpenSSL):

```bash
openssl rand -hex 32
```

Keep this token handy — both `agent.toml` (Windows) and `config.toml` (Mac) use the exact same `auth_token`.

### 2. Set Up Windows Agent (`winbridge-agent`)

On your Windows machine (PowerShell):

```powershell
git clone https://github.com/37chengshan/winbridge.git
cd winbridge

# Build release binary
cargo build --release -p winbridge-agent

# Install binary & starter config
New-Item -ItemType Directory -Force -Path "F:\dev\winbridge", "$env:APPDATA\winbridge" | Out-Null
Copy-Item "target\release\winbridge-agent.exe" "F:\dev\winbridge\winbridge-agent.exe" -Force
Copy-Item "deploy\agent.toml.example" "$env:APPDATA\winbridge\agent.toml"
```

Edit `%APPDATA%\winbridge\agent.toml`:
- Set `auth_token` to the 64-char hex token you generated.
- Adjust `allowed_roots` (e.g. `["D:\\", "F:\\"]`), `wsl_default_distro`, and optional `android_sdk_path` / `mumu_manager_path`.
- *(Optional, for same-LAN direct access)* Set `lan_bind_addr = "<WIN_LAN_IP>:17777"`.

Run manually to verify:

```powershell
F:\dev\winbridge\winbridge-agent.exe "$env:APPDATA\winbridge\agent.toml"
```

*(Optional)* Install the **zero-black-window self-healing watchdog** (Task Scheduler + Startup shortcut, checks agent + `frpc` every 2 minutes):

```powershell
.\deploy\scripts\install-win-services.ps1
```

### 3. Set Up Transport (Choose LAN Direct or `frp` STCP Relay)

- **Option A — Same LAN Direct (~2 ms)**:
  - Set `lan_bind_addr = "<WIN_LAN_IP>:17777"` in Windows `agent.toml` and allow TCP `17777` on Windows Private Firewall.
  - Point Mac `config.toml` directly to `http://<WIN_LAN_IP>:17777`.
- **Option B — Remote Internet via `frp` STCP + Forced TLS (Zero Public Ports)**:
  - Copy and customize the three templates in [`deploy/frp/`](deploy/frp/):
    - Relay server: [`deploy/frp/frps.toml.example`](deploy/frp/frps.toml.example)
    - Windows client: [`deploy/frp/frpc-win.toml.example`](deploy/frp/frpc-win.toml.example) → `%APPDATA%\winbridge\frpc.toml`
    - Mac visitor: [`deploy/frp/frpc-mac.toml.example`](deploy/frp/frpc-mac.toml.example) → `~/.config/winbridge/frpc.toml`
  - *(Optional)* If Mac uses FlClash/Clash TUN, see [`deploy/flclash-mac-override.yaml`](deploy/flclash-mac-override.yaml) to route your relay `DIRECT`.

> You can also configure **both** in Mac `config.toml` via `endpoints = ["http://<WIN_LAN_IP>:17777", "http://127.0.0.1:17777"]` — WinBridge automatically picks the fastest healthy endpoint and fails over seamlessly.

### 4. Install Mac CLI & MCP Server (`winbridge`)

```bash
git clone https://github.com/37chengshan/winbridge.git
cd winbridge
./deploy/scripts/install-mac.sh
```

The script compiles `winbridge` in release mode, installs it to `~/.local/bin/winbridge`, and creates `~/.config/winbridge/config.toml` (`chmod 600`).

Edit `~/.config/winbridge/config.toml` to fill in your `auth_token` and `endpoint` / `endpoints`, then verify:

```bash
winbridge health
winbridge gpu
```

---

## MCP Server Integration

`winbridge mcp` starts a standard **Model Context Protocol (MCP)** stdio server exposing **28 tools** across health, filesystem, execution, background jobs, GPU, Android emulators, disk audit, locks, and custom modules.

### Example MCP Client Configuration (Antigravity / Claude Code / Codex / Cursor)

```json
{
  "mcpServers": {
    "winbridge": {
      "command": "/Users/<YOUR_USER>/.local/bin/winbridge",
      "args": ["mcp"],
      "env": {
        "WINBRIDGE_OWNER": "claude"
      }
    }
  }
}
```

> Set a distinct `WINBRIDGE_OWNER` per agent (e.g. `antigravity`, `claude`, `codex`) so resource leases and background jobs clearly identify their owner.

### Agent Skill

An agent skill guide is included at [`skill/win-dev/SKILL.md`](skill/win-dev/SKILL.md). Copy or symlink it into your agent's skills directory (e.g. `~/.agents/skills/win-dev/`) to give AI agents full workflow and multi-agent locking instructions.

### Exposed MCP Tools (28)

| Category | Tools |
| :--- | :--- |
| **System & GPU** | `win_health`, `win_gpu`, `win_disk_audit` |
| **Filesystem (Win & WSL2)** | `win_fs_read`, `win_fs_write`, `win_fs_edit`, `win_fs_list`, `win_fs_search`, `win_fs_push`, `win_fs_pull` |
| **Execution & Jobs** | `win_exec`, `win_job_start`, `win_job_list`, `win_job_logs`, `win_job_kill` |
| **Android Emulators** | `win_emu_list`, `win_emu_start`, `win_emu_stop`, `win_emu_install`, `win_emu_adb`, `win_emu_screenshot`, `win_emu_attach` |
| **Multi-Agent Locks** | `win_lock_list`, `win_lock_acquire`, `win_lock_release` |
| **Custom Modules** | `win_module_list`, `win_module_scaffold`, `win_module_run` |

---

## Common CLI Commands

```bash
# Health, RAM, active locks & GPU telemetry
winbridge health
winbridge gpu

# Windows & WSL2 commands and file operations
winbridge wsl "uname -a && ls -la /mnt/f/dev"
winbridge exec --runtime pwsh --cwd "F:\dev" "dir"
winbridge fs ls "F:\dev"
winbridge fs read --wsl "/home/user/project/main.py" --start 1 --end 80
winbridge fs push ./dataset.bin "F:\dev\dataset.bin"   # zstd-compressed transfer

# Detached background jobs (survives Mac sleep/disconnect)
winbridge job start --runtime wsl --name train "python3 train.py"
winbridge job list
winbridge job logs <job-id>
winbridge job kill <job-id>

# Android Emulator workflow (official AVD or MuMu)
winbridge emu list
winbridge emu start --kind avd                       # or --kind mumu
winbridge emu install path/to/app-debug.apk          # SHA256 dedup + zstd streaming
winbridge emu attach --bg                            # bridges remote ADB -> 127.0.0.1:15555
winbridge emu screenshot --out /tmp/emu.png
winbridge emu reverse 8080 8080                      # expose Mac localhost:8080 to emulator
winbridge emu screen                                 # open local scrcpy window

# Dynamic loopback TCP forwarding
winbridge port forward 8888 8888

# Multi-agent TTL resource locks
winbridge lock list
winbridge lock acquire gpu:0 --ttl 600 --reason "cuda training"
winbridge lock release gpu:0

# Extensible custom CLI modules (~/.config/winbridge/modules/)
winbridge mod list
winbridge mod scaffold my-tool --desc "My custom workflow"
winbridge my-tool --help
```

---

## Repository Structure

```text
winbridge/
├── crates/
│   ├── winbridge-core/   # Shared protocol types & PrivacyGuard redaction engine
│   ├── winbridge-agent/  # Windows native HTTP/WS daemon (127.0.0.1 / RFC1918 only)
│   └── winbridge-cli/    # Mac/Linux unified CLI, MCP stdio server & module loader
├── deploy/
│   ├── agent.toml.example
│   ├── config.toml.example
│   ├── flclash-mac-override.yaml
│   ├── frp/              # frps / frpc STCP TLS templates
│   └── scripts/          # install-mac.sh, install-win-services.ps1, upgrade-win.sh
├── skill/
│   └── win-dev/SKILL.md  # Agent skill instructions
├── Cargo.toml
├── LICENSE
├── README.md
└── README_CN.md
```

---

## Security & Privacy Model

1. **Loopback-First Binding**: `winbridge-agent` refuses non-loopback `bind_addr` and strictly rejects public IPs or `0.0.0.0` for `lan_bind_addr`.
2. **Constant-Time Auth**: All agent API endpoints require a Bearer token (`>= 16` chars) verified in constant time.
3. **Filesystem Sandbox**: Windows file ops are restricted to `allowed_roots` with built-in sensitive path denylist protection.
4. **Port Tunnel Allowlist**: `/v1/tcp` WebSocket tunneling only connects to `127.0.0.1` ports in `allowed_tunnel_ports` and explicitly blocks sensitive ports (`22`, `135`, `139`, `445`, `3389`, `5985`, `5986`, `7890`, `9090`, `17777`).
5. **Output Redaction**: All CLI, MCP, and custom module outputs pass through `PrivacyGuard` before reaching your terminal or LLM context.

---

## License

[MIT](LICENSE)
