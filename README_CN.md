# WinBridge

[![Rust](https://img.shields.io/badge/Rust-2021-orange.svg)](https://www.rust-lang.org/)
[![MCP](https://img.shields.io/badge/MCP-Stdio%20Server-blue.svg)](https://modelcontextprotocol.io/)
[![License: MIT](https://img.shields.io/badge/License-MIT-green.svg)](LICENSE)

[English](README.md) | **简体中文**

**WinBridge** 是一个隐私优先、前后端解耦的纯 **Rust** 远程开发桥接工具（**CLI + MCP Server + 可扩展模块**），让你在 macOS（或 Linux）终端及 AI 编程助手（**Antigravity**、**Claude Code**、**Codex**、**Cursor** 等）中安全高效地操控远程 Windows GPU / WSL2 / Android 模拟器工作站。

---

## 核心特性

- **双端纯 Rust 单二进制**：
  - `winbridge`（Mac / Linux 端）：集独立 CLI、官方 Rust **MCP stdio 服务器**（基于 `rmcp`，内置 28 个工具）与自定义插件加载器于一体。
  - `winbridge-agent`（Windows 端）：轻量级原生 HTTP/WebSocket 守护进程，支持无黑框运行（`no_window`）与静默自愈计划任务看门狗。
- **内置隐私保护中间件（`PrivacyGuard`）**：
  - 所有 CLI、MCP 与自定义模块输出自动脱敏：精确替换自定义主机/用户别名，过滤非回环 IPv4/IPv6、MAC 地址与 Token/密钥片段，同时智能保留内核/软件版本号。
  - 默认拦截主机网络探测命令（`ipconfig`、`ipinfo.io` 等），严格限定 Windows 文件根目录白名单（如 `D:\`、`F:\`）与敏感路径黑名单（`.ssh`、凭据目录、代理配置等）。
  - 仓库零密钥：所有配置与凭据仅存放于本地 `~/.config/winbridge/`（`0600`）与 `%APPDATA%\winbridge\`。
- **双路径低延迟传输 & 零公网服务端口暴露**：
  - **局域网直连（~2 ms）**：可选 RFC1918 私网监听（代码层严格拒绝 `0.0.0.0` 与公网 IP）。
  - **跨网加密中继**：配合 `fatedier/frp` v0.72+ 的 **STCP + 强制 TLS** 模式，中继与 Windows 均不暴露任何公网服务端口。
  - 支持多端点配置，自动探测最低延迟路径并故障切换。
- **远程 Android 模拟器 & GPU 开发闭环**：
  - 完整管理官方 **Android AVD** 与 **MuMu** 模拟器：支持 **SHA256 去重 + zstd 流式极速安装 APK**、远程 ADB 桥接到 Mac `127.0.0.1:15555`、`adb reverse` 反向映射 Mac 本地服务、截图拉取及本地 `scrcpy` 投屏。
  - 支持脱离会话的后台长任务（`pwsh` / `cmd` / `wsl`，Mac 休眠或断网不中断）、NVIDIA GPU 遥测与只读磁盘审计。
- **多 Agent 并发防冲突**：
  - 内置服务端 TTL 资源锁（`emu:*`、`gpu:0`、`path:*`）与 `WINBRIDGE_OWNER` 调用方标识，避免多个 AI Agent 同时抢占模拟器或显存。
- **可扩展自定义 CLI 模块**：
  - 将任意脚本或二进制放入 `~/.config/winbridge/modules/winbridge-<name>`，即可直接通过 `winbridge <name>` 或 MCP `win_module_run` 调用，输出同样自动经过 `PrivacyGuard` 脱敏。

---

## 系统架构

```text
┌──────────────────────────────────────────────────────────┐
│ Mac / Linux 开发机                                       │
│  AI Agents (Antigravity / Claude Code / Codex) / 终端    │
│         │                                                │
│         ▼  (CLI 或 MCP stdio)                            │
│  winbridge  ──► PrivacyGuard (脱敏与策略拦截)            │
│         │                                                │
│         ├── 路径 A（同局域网 ~2ms）：RFC1918 私网直连    │
│         └── 路径 B（跨公网）：frpc STCP Visitor          │
└─────────────────────────────┬────────────────────────────┘
                              │ TLS 加密（无公网服务端口）
                              ▼
                  ┌───────────────────────┐
                  │ 自建 frps 中继        │
                  │ (STCP + 强制 TLS)     │
                  └───────────┬───────────┘
                              │ 仅出站 TLS
┌─────────────────────────────▼────────────────────────────┐
│ Windows 开发工作站                                       │
│  frpc STCP Server ──► 127.0.0.1:17777 (winbridge-agent)  │
│    ├── 常量时间 Bearer 鉴权 + 目录沙箱                   │
│    ├── 文件读写/搜索 (Win + WSL2) & zstd 二进制传输      │
│    ├── 命令执行 (pwsh / cmd / wsl) & 后台常驻任务        │
│    ├── NVIDIA GPU 遥测 & 并行只读磁盘审计                │
│    ├── Android AVD / MuMu 生命周期 + 极速装包            │
│    ├── 仅限 Loopback 的 WebSocket TCP 端口隧道           │
│    └── 多 Agent TTL 资源租约锁                           │
└──────────────────────────────────────────────────────────┘
```

---

## 快速安装

### 环境要求

- **双端**：[Rust 工具链](https://rustup.rs/)（`cargo` 1.78+）
- **Mac 端（可选，Android 模拟器场景）**：`adb`（`brew install android-platform-tools`）与 `scrcpy`（`brew install scrcpy`）
- **跨公网访问（可选）**：[`fatedier/frp`](https://github.com/fatedier/frp/releases) v0.72+（部署在中继 VPS、Windows 与 Mac）

### 第 1 步：生成共享鉴权 Token

在 Mac/Linux 终端执行：

```bash
openssl rand -hex 32
```

生成的 64 位随机串将同时填入 Windows 的 `agent.toml` 与 Mac 的 `config.toml` 的 `auth_token` 字段。

### 第 2 步：部署 Windows 端（`winbridge-agent`）

在 Windows PowerShell 中执行：

```powershell
git clone https://github.com/37chengshan/winbridge.git
cd winbridge

# 编译 release 版本
cargo build --release -p winbridge-agent

# 复制二进制与默认配置模板
New-Item -ItemType Directory -Force -Path "F:\dev\winbridge", "$env:APPDATA\winbridge" | Out-Null
Copy-Item "target\release\winbridge-agent.exe" "F:\dev\winbridge\winbridge-agent.exe" -Force
Copy-Item "deploy\agent.toml.example" "$env:APPDATA\winbridge\agent.toml"
```

编辑 `%APPDATA%\winbridge\agent.toml`：
- 填入第 1 步生成的 `auth_token`。
- 按需调整 `allowed_roots`（如 `["D:\\", "F:\\"]`）、`wsl_default_distro` 及可选的 `android_sdk_path` / `mumu_manager_path`。
- *（可选，同局域网直连）* 配置 `lan_bind_addr = "<Windows局域网IP>:17777"`。

手动启动测试：

```powershell
F:\dev\winbridge\winbridge-agent.exe "$env:APPDATA\winbridge\agent.toml"
```

*（可选）* 安装**零黑框开机自启 + 每 2 分钟自愈看门狗**（自动巡检 `winbridge-agent` 与 `frpc` 存活与连接状态）：

```powershell
.\deploy\scripts\install-win-services.ps1
```

### 第 3 步：配置网络通道（局域网直连 或 `frp` STCP 中继）

- **方案 A — 同局域网直连（~2 ms）**：
  - 在 Windows `agent.toml` 中设置 `lan_bind_addr = "<Windows局域网IP>:17777"`，并在 Windows 专用网络防火墙放行 TCP `17777`。
  - 在 Mac `config.toml` 中填写 `endpoint = "http://<Windows局域网IP>:17777"`。
- **方案 B — 跨公网 `frp` STCP + 强制 TLS（零公网服务端口）**：
  - 参考 [`deploy/frp/`](deploy/frp/) 中的三份模板完成配置：
    - 中继服务器：[`deploy/frp/frps.toml.example`](deploy/frp/frps.toml.example)
    - Windows 端：[`deploy/frp/frpc-win.toml.example`](deploy/frp/frpc-win.toml.example) → `%APPDATA%\winbridge\frpc.toml`
    - Mac 端：[`deploy/frp/frpc-mac.toml.example`](deploy/frp/frpc-mac.toml.example) → `~/.config/winbridge/frpc.toml`
  - *（可选）* 如果 Mac 开启了 FlClash/Clash TUN 代理，可参考 [`deploy/flclash-mac-override.yaml`](deploy/flclash-mac-override.yaml) 仅对中继地址放行 `DIRECT`。

> **推荐组合**：在 Mac `config.toml` 中同时配置 `endpoints = ["http://<Windows局域网IP>:17777", "http://127.0.0.1:17777"]`，在家走 2ms 局域网直连，出门自动无缝切换到 `frp` 加密隧道。

### 第 4 步：一键安装 Mac 端 CLI & MCP Server（`winbridge`）

```bash
git clone https://github.com/37chengshan/winbridge.git
cd winbridge
./deploy/scripts/install-mac.sh
```

脚本会自动编译 release 版 `winbridge`，安装到 `~/.local/bin/winbridge`，并初始化 `~/.config/winbridge/config.toml`（权限 `0600`）。

编辑 `~/.config/winbridge/config.toml` 填入 `auth_token` 与 `endpoint` / `endpoints`，然后验证连通性：

```bash
winbridge health
winbridge gpu
```

---

## MCP Server 接入指南

运行 `winbridge mcp` 即可启动标准 **MCP (Model Context Protocol)** stdio 服务，向 AI Agent 暴露 **28 个工具**。

### MCP 客户端配置示例（Antigravity / Claude Code / Codex / Cursor）

```json
{
  "mcpServers": {
    "winbridge": {
      "command": "/Users/<你的用户名>/.local/bin/winbridge",
      "args": ["mcp"],
      "env": {
        "WINBRIDGE_OWNER": "antigravity"
      }
    }
  }
}
```

> 建议为不同 AI 工具设置不同的 `WINBRIDGE_OWNER`（如 `antigravity`、`claude`、`codex`），便于后台任务与资源锁区分归属。

### 配套 Agent Skill

仓库自带 [`skill/win-dev/SKILL.md`](skill/win-dev/SKILL.md)，可复制或软链到你的 Agent 技能目录（如 `~/.agents/skills/win-dev/`），让 AI 自动遵循最佳实践与多 Agent 锁规范。

### 暴露的 MCP 工具一览（共 28 个）

| 分类 | 工具列表 |
| :--- | :--- |
| **系统与 GPU** | `win_health`、`win_gpu`、`win_disk_audit` |
| **文件操作（Win & WSL2）** | `win_fs_read`、`win_fs_write`、`win_fs_edit`、`win_fs_list`、`win_fs_search`、`win_fs_push`、`win_fs_pull` |
| **命令与后台任务** | `win_exec`、`win_job_start`、`win_job_list`、`win_job_logs`、`win_job_kill` |
| **Android 模拟器** | `win_emu_list`、`win_emu_start`、`win_emu_stop`、`win_emu_install`、`win_emu_adb`、`win_emu_screenshot`、`win_emu_attach` |
| **多 Agent 资源锁** | `win_lock_list`、`win_lock_acquire`、`win_lock_release` |
| **自定义模块** | `win_module_list`、`win_module_scaffold`、`win_module_run` |

---

## 常用 CLI 命令速查

```bash
# 健康检查、可用内存、活跃锁与 GPU 状态
winbridge health
winbridge gpu

# Windows / WSL2 命令执行与文件操作
winbridge wsl "uname -a && ls -la /mnt/f/dev"
winbridge exec --runtime pwsh --cwd "F:\dev" "dir"
winbridge fs ls "F:\dev"
winbridge fs read --wsl "/home/user/project/main.py" --start 1 --end 80
winbridge fs push ./dataset.bin "F:\dev\dataset.bin"   # zstd 压缩传输

# 后台常驻任务（Mac 休眠/断网不中断）
winbridge job start --runtime wsl --name train "python3 train.py"
winbridge job list
winbridge job logs <job-id>
winbridge job kill <job-id>

# Android 模拟器工作流（支持官方 AVD 与 MuMu）
winbridge emu list
winbridge emu start --kind avd                       # 或 --kind mumu
winbridge emu install path/to/app-debug.apk          # SHA256 去重 + zstd 流式传输
winbridge emu attach --bg                            # 远程 ADB 桥接到 Mac 127.0.0.1:15555
winbridge emu screenshot --out /tmp/emu.png
winbridge emu reverse 8080 8080                      # 将 Mac 本地 8080 反向暴露给模拟器
winbridge emu screen                                 # 打开本地 scrcpy 窗口

# 动态 Loopback TCP 端口转发
winbridge port forward 8888 8888

# 多 Agent TTL 资源锁
winbridge lock list
winbridge lock acquire gpu:0 --ttl 600 --reason "cuda training"
winbridge lock release gpu:0

# 自定义 CLI 扩展模块（~/.config/winbridge/modules/）
winbridge mod list
winbridge mod scaffold my-tool --desc "My custom workflow"
winbridge my-tool --help
```

---

## 仓库目录结构

```text
winbridge/
├── crates/
│   ├── winbridge-core/   # 协议类型与 PrivacyGuard 脱敏引擎
│   ├── winbridge-agent/  # Windows 原生 HTTP/WS 守护进程（仅 127.0.0.1 / RFC1918）
│   └── winbridge-cli/    # Mac/Linux 统一 CLI、MCP stdio 服务与插件加载器
├── deploy/
│   ├── agent.toml.example
│   ├── config.toml.example
│   ├── flclash-mac-override.yaml
│   ├── frp/              # frps / frpc STCP TLS 配置模板
│   └── scripts/          # install-mac.sh、install-win-services.ps1、upgrade-win.sh
├── skill/
│   └── win-dev/SKILL.md  # Agent Skill 使用规范
├── Cargo.toml
├── LICENSE
├── README.md
└── README_CN.md
```

---

## 安全与隐私模型

1. **强制回环/私网监听**：`winbridge-agent` 强制要求主监听为 `127.0.0.1` 或 `[::1]`；可选 `lan_bind_addr` 仅允许 RFC1918 私网段，严格拒绝公网 IP 与 `0.0.0.0`。
2. **常量时间鉴权**：所有接口强制校验 Bearer Token（不少于 16 位）并使用常量时间比对。
3. **文件系统沙箱**：Windows 读写严格限定在 `allowed_roots` 内，并内置敏感路径黑名单保护。
4. **隧道端口白名单**：`/v1/tcp` 仅允许转发 `127.0.0.1` 上的白名单端口，默认禁止 `22`、`135`、`139`、`445`、`3389`、`5985`、`5986`、`7890`、`9090`、`17777` 等高危端口。
5. **输出自动脱敏**：所有 CLI、MCP 与自定义模块输出均强制经过 `PrivacyGuard` 清洗后再返回给终端或大模型上下文。

---

## 开源协议

[MIT](LICENSE)
