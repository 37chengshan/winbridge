---
name: win-dev
description: Operate a remote Windows development workstation (NVIDIA GPU, WSL2 Ubuntu, Android AVD & MuMu emulators, configured dev drives) from Mac via the decoupled Rust `winbridge` CLI and `winbridge` MCP server. Use when developing Android apps on Mac while running/testing on a Windows emulator, editing or running code on Windows/WSL2, running GPU jobs, or extending `winbridge` with new custom CLI modules.
---

# WinBridge Remote Windows Development Skill

`winbridge` is a decoupled, privacy-preserving Rust bridge (`CLI` + `MCP` + extensible module plugins) connecting your Mac agent to your remote Windows node (`win-gpu`).

## 1. Privacy & Security Rules (Mandatory)
- **Never** hardcode, print, log, or commit real IP addresses, hostnames, usernames, tokens, or proxy configs. Always refer to the remote machine by its logical alias `win-gpu`.
- **All MCP & CLI outputs** automatically pass through `PrivacyGuard` redaction. Never attempt to bypass redaction or probe Windows public/LAN/overlay IPs (`ipconfig`, `ipinfo.io`, FlClash configs, `.ssh`, etc.).
- Windows file operations are scoped to authorized development roots (`D:\`, `F:\`) and WSL2 Linux paths (`/home/...`, `/mnt/d/...`, `/mnt/f/...`, `/tmp/...`).

## 2. Core Workflows

### A. Android Workflow (Edit on Mac, Run Official Android AVD on Windows)
Keep source code editing and Gradle builds on Mac for zero latency, and run/verify on the Windows **official Android AVD** (`--kind avd`):
> **IMPORTANT EMULATOR POLICY**: Always use the **official Android AVD (`--kind avd`)** for mobile UI, layout, and split-screen testing so screen metrics and system behavior match real Android phones. **Do NOT use MuMu (`--kind mumu`)** unless the user explicitly asks for it (MuMu's virtual display / split-screen differs from real phones).

1. Check/start emulator (defaults to official `avd`):
   - CLI: `winbridge emu list` / `winbridge emu start --kind avd` (add `--name <avd_name>` if multiple AVDs exist)
   - MCP: `win_emu_list` / `win_emu_start` (defaults to `kind: "avd"`)
   - Note: `emu start` polls up to ~24s to avoid MCP timeouts; if it returns `"launched (still booting)"`, wait 5–10s and poll `win_emu_list` or `win_emu_adb(["shell", "getprop", "sys.boot_completed"])`.
2. Build APK locally on Mac (e.g. `./gradlew assembleDebug`).
3. Fast-install APK onto Windows emulator (SHA256 cache dedup + zstd compression):
   - CLI: `winbridge emu install <path/to/app-debug.apk>`
   - MCP: `win_emu_install`
4. Inspect/verify app on emulator:
   - Run ADB commands (`logcat`, `am start`, `uiautomator`): `winbridge emu adb -- <args...>` / `win_emu_adb`
   - Capture screenshot to Mac: `winbridge emu screenshot --out /tmp/emu.png` / `win_emu_screenshot`
   - Bridge ADB port to Mac (non-blocking & idempotent for concurrent agents!): `winbridge emu attach --bg` or MCP `win_emu_attach` (binds `127.0.0.1:15555` and runs `adb connect`; reuses existing bridge if already bound)
   - Reverse forward Mac local server to emulator: `winbridge emu reverse <emu_port> <mac_port>`
   - Human visual window on Mac: `winbridge emu screen` (uses `scrcpy`)

### B. Remote Development on Windows (`D:\`, `F:\`) & WSL2 (`Ubuntu-22.04`)
Prefer **WSL2** (`--wsl` / `runtime: "wsl"`) for Linux/Python/Rust/Docker workflows when convenient; use `pwsh` for native Windows/CUDA/DirectX/emulator tasks.
- Health & RAM pre-check: `winbridge health` / `win_health` (reports `free_ram_gb`, `active_jobs`, `active_locks` — verify sufficient free RAM before launching AVD/GPU jobs).
- Files: `winbridge fs read|write|edit|ls|search` (add `--wsl` for Linux paths, including `fs search --wsl`), plus zstd binary transfer `winbridge fs push <local> <remote>` / `winbridge fs pull <remote> <local>` (or MCP `win_fs_push` / `win_fs_pull`).
- Commands: `winbridge wsl "<cmd>"` or `winbridge exec --runtime pwsh --cwd "F:\dev" "<cmd>"` or MCP `win_exec`.
- Long GPU / build jobs (survives Mac sleep/disconnect): `winbridge job start --runtime wsl --name train "<cmd>"`, then `winbridge job list` / `winbridge job logs <id>` / `winbridge job kill <id>` (or MCP `win_job_*`).
- GPU telemetry: `winbridge gpu` / MCP `win_gpu`.

## 3. Extending `winbridge` with Custom CLI Modules
Agents are explicitly allowed and encouraged to create reusable custom CLI modules whenever a repeated workflow emerges (e.g., `app-deploy`, `comfy-run`, `cuda-bench`, `log-watch`).

### How Modules Work
- Directory: `~/.config/winbridge/modules/`
- Naming:
  - Executable script or compiled binary: `winbridge-<name>` (`chmod +x`)
  - Optional metadata manifest: `<name>.json` with `{"name": "<name>", "description": "...", "usage": "winbridge <name> ..."}`
- Runtime environment provided automatically by `winbridge`:
  - `WINBRIDGE_BIN`: absolute path to the main `winbridge` CLI binary (compose built-in subcommands safely!)
  - `WINBRIDGE_MODULES_DIR`: modules directory
- Output of every custom module is **automatically sanitized by `PrivacyGuard`** when invoked via `winbridge <name>`, `winbridge mod run <name>`, or MCP `win_module_run`.

### Creating & Using a New Module
1. Scaffold:
   - CLI: `winbridge mod scaffold <name> --desc "<what it does>"`
   - MCP: `win_module_scaffold`
2. Edit `~/.config/winbridge/modules/winbridge-<name>` to implement the workflow by calling `"$WINBRIDGE_BIN" ...`.
3. Verify:
   - `winbridge mod list`
   - `winbridge <name> [args...]` (or MCP `win_module_run`)
4. Never store real IPs, hostnames, or secrets inside custom modules.

### Built-in Gated Admin Module (`winbridge admin`)
- By default, `winbridge-agent` runs as a **Standard User** (least privilege).
- For system-level operations requiring Windows Administrator privileges (e.g., `powercfg`, `DISM`, `diskpart`, `C:\ProgramData` / `C:\Windows`), use the gated module `winbridge admin --confirm-admin exec "<powershell>"` (routed over the encrypted STCP SSH channel and automatically redacted by `PrivacyGuard`).
- **MANDATORY CONFIRMATION GATE**: Agents **MUST NEVER** call `winbridge admin` proactively. You MUST first explain the exact admin command to the user and receive explicit user confirmation in the current conversation before passing `--confirm-admin`.

## 4. Multi-Agent Concurrency & Conflict Prevention (Antigravity / Claude Code / Codex / OMP)
Multiple agents on Mac may share `win-gpu` simultaneously. Always follow these rules to prevent collisions:
1. **Caller Identity**: Each MCP config sets `WINBRIDGE_OWNER` (`antigravity` / `claude` / `codex` / `omp`). When using CLI directly in a subagent, pass `--owner <agent-name>` (or set `WINBRIDGE_OWNER`).
2. **Acquire TTL Leases Before Exclusive Operations**:
   - Check active leases first: `winbridge lock list` / `win_lock_list`.
   - **Emulator testing**: Before installing APKs or running UI automation on an emulator, acquire `emu:<serial>` (or `emu:default`), e.g. `winbridge lock acquire emu:127.0.0.1:16384 --ttl 300 --reason "android ui test"`. Release when finished (`winbridge lock release ...`).
   - **If an emulator is leased by another agent**: Do NOT stomp on it. Either wait for release OR start a separate MuMu instance (`winbridge emu start --kind mumu --index 1`, which uses port `16416`) or an AVD instance (`--kind avd`) and bridge it on a distinct Mac local port (`--local-port 15556`).
   - **GPU jobs**: Before launching heavy CUDA training/inference, acquire `gpu:0` so two agents do not OOM the GPU simultaneously.
   - **Shared directories/files**: Acquire `path:<normalized-path>` before multi-file refactors on `D:\` / `F:\`; single-file writes/edits are automatically serialized per path on the server.
3. **Background Jobs**: Always check `owner` in `winbridge job list` / `win_job_list`; never kill jobs owned by another agent unless the user explicitly asks.
4. **Custom Modules**: Prefix new modules by domain (e.g. `app-*`, `gpu-*`) and check `winbridge mod list` before scaffolding to avoid overwriting another agent's module.
