use crate::client::BridgeClient;
use crate::modules;
use anyhow::Result;
use rmcp::{
    handler::server::wrapper::Parameters, schemars, tool, tool_router, transport::stdio, ServiceExt,
};
use serde::Deserialize;
use std::path::PathBuf;
use winbridge_core::{
    DiskAuditRequest, EmuActionRequest, EmuAdbRequest, EmulatorKind, ExecRequest, FsEditRequest,
    FsListRequest, FsReadRequest, FsSearchRequest, FsWriteRequest, JobStartRequest,
    LockAcquireRequest, LockReleaseRequest, RuntimeKind,
};

#[derive(Clone)]
pub struct WinBridgeMcp {
    client: BridgeClient,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ReadParams {
    /// Absolute path on Windows (D:\... or F:\...) or Linux path when wsl=true (/home/..., /mnt/f/...)
    path: String,
    start_line: Option<usize>,
    end_line: Option<usize>,
    #[serde(default)]
    wsl: bool,
    wsl_distro: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct WriteParams {
    path: String,
    content: String,
    #[serde(default)]
    append: bool,
    #[serde(default)]
    wsl: bool,
    wsl_distro: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct EditParams {
    path: String,
    target: String,
    replacement: String,
    #[serde(default)]
    replace_all: bool,
    #[serde(default)]
    wsl: bool,
    wsl_distro: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ListParams {
    path: String,
    max_depth: Option<usize>,
    #[serde(default)]
    wsl: bool,
    wsl_distro: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct SearchParams {
    path: String,
    pattern: String,
    glob: Option<String>,
    #[serde(default)]
    case_sensitive: bool,
    max_results: Option<usize>,
    #[serde(default)]
    wsl: bool,
    wsl_distro: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct FsPushParams {
    /// Local Mac file path to compress (zstd) and upload
    local_path: String,
    /// Destination path on Windows (D:\ or F:\)
    remote_path: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct FsPullParams {
    /// Source path on Windows (D:\ or F:\)
    remote_path: String,
    /// Destination local Mac file path
    local_path: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct EmuAttachParams {
    /// Remote ADB port on Windows (auto-detected if omitted; AVD defaults to 5555)
    remote_port: Option<u16>,
    /// Local Mac loopback port (defaults to 15555)
    local_port: Option<u16>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ExecParams {
    command: String,
    cwd: Option<String>,
    /// One of: "pwsh", "cmd", "wsl"
    #[serde(default = "default_runtime_str")]
    runtime: String,
    wsl_distro: Option<String>,
    timeout_secs: Option<u64>,
}

fn default_runtime_str() -> String {
    "pwsh".to_string()
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct JobStartParams {
    command: String,
    cwd: Option<String>,
    #[serde(default = "default_runtime_str")]
    runtime: String,
    wsl_distro: Option<String>,
    name: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct JobIdParams {
    id: String,
    tail: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct EmuActionParams {
    /// "avd" (default & strongly recommended for real Android phone UI/split-screen fidelity) or "mumu" (only if user explicitly asks)
    #[serde(default = "default_emu_kind_str")]
    kind: String,
    /// AVD name (for avd) or serial (for stop avd)
    name: Option<String>,
    /// MuMu instance index (only when kind="mumu")
    index: Option<u32>,
    #[serde(default)]
    headless: bool,
    #[serde(default = "default_true")]
    wait_boot: bool,
}

fn default_emu_kind_str() -> String {
    "avd".to_string()
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct EmuInstallParams {
    /// Local Mac path to the compiled APK (e.g. from local Gradle build)
    local_apk_path: String,
    serial: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct EmuAdbParams {
    args: Vec<String>,
    serial: Option<String>,
    timeout_secs: Option<u64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct EmuScreenshotParams {
    /// Local Mac path where the PNG screenshot will be saved
    save_to: String,
    serial: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct DiskAuditParams {
    #[serde(default)]
    drives: Vec<String>,
    #[serde(default = "default_min_mb")]
    min_large_file_mb: u64,
}

fn default_min_mb() -> u64 {
    500
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ModuleRunParams {
    name: String,
    #[serde(default)]
    args: Vec<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ModuleScaffoldParams {
    name: String,
    description: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct LockAcquireParams {
    /// Resource key: e.g. "emu:default", "emu:127.0.0.1:16384", "gpu:0", "path:f:\\dev\\proj"
    resource: String,
    /// Lease TTL in seconds (default 300, max 3600; auto-expires to prevent deadlocks)
    ttl_secs: Option<u64>,
    reason: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct LockReleaseParams {
    resource: String,
    #[serde(default)]
    force: bool,
}

fn parse_runtime(s: &str) -> RuntimeKind {
    match s.to_ascii_lowercase().as_str() {
        "wsl" | "linux" => RuntimeKind::Wsl,
        "cmd" => RuntimeKind::Cmd,
        _ => RuntimeKind::Pwsh,
    }
}

fn parse_emu_kind(s: &str) -> EmulatorKind {
    match s.to_ascii_lowercase().as_str() {
        "mumu" => EmulatorKind::Mumu,
        _ => EmulatorKind::Avd,
    }
}

impl WinBridgeMcp {
    fn format_redacted<T: serde::Serialize>(&self, val: &T) -> String {
        let redacted = self.client.guard.redact_json(val);
        serde_json::to_string_pretty(&redacted).unwrap_or_else(|_| "{}".to_string())
    }

    fn format_err(&self, e: anyhow::Error) -> String {
        format!("ERROR: {}", self.client.guard.redact(&e.to_string()))
    }
}

#[tool_router(server_handler)]
impl WinBridgeMcp {
    #[tool(description = "Check connection health, allowed roots, and WSL distro on the remote Windows dev node (privacy-redacted).")]
    async fn win_health(&self) -> String {
        match self.client.health().await {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "Read a UTF-8 file from Windows (D:\\, F:\\) or WSL2 (/home, /mnt/d, /mnt/f) with optional line range.")]
    async fn win_fs_read(&self, Parameters(p): Parameters<ReadParams>) -> String {
        let req = FsReadRequest {
            path: p.path,
            start_line: p.start_line,
            end_line: p.end_line,
            wsl: p.wsl,
            wsl_distro: p.wsl_distro,
        };
        match self.client.fs_read(&req).await {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "Write or append a UTF-8 file on Windows (D:\\, F:\\) or WSL2.")]
    async fn win_fs_write(&self, Parameters(p): Parameters<WriteParams>) -> String {
        let req = FsWriteRequest {
            path: p.path,
            content: p.content,
            append: p.append,
            wsl: p.wsl,
            wsl_distro: p.wsl_distro,
        };
        match self.client.fs_write(&req).await {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "Perform an exact text replacement edit on a file in Windows (D:\\, F:\\) or WSL2.")]
    async fn win_fs_edit(&self, Parameters(p): Parameters<EditParams>) -> String {
        let req = FsEditRequest {
            path: p.path,
            target: p.target,
            replacement: p.replacement,
            replace_all: p.replace_all,
            wsl: p.wsl,
            wsl_distro: p.wsl_distro,
        };
        match self.client.fs_edit(&req).await {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "List files and directories on Windows (D:\\, F:\\) or WSL2.")]
    async fn win_fs_list(&self, Parameters(p): Parameters<ListParams>) -> String {
        let req = FsListRequest {
            path: p.path,
            max_depth: p.max_depth,
            wsl: p.wsl,
            wsl_distro: p.wsl_distro,
        };
        match self.client.fs_list(&req).await {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "Fast regex search across files in Windows D:\\/F:\\ or WSL2 (when wsl=true).")]
    async fn win_fs_search(&self, Parameters(p): Parameters<SearchParams>) -> String {
        let req = FsSearchRequest {
            path: p.path,
            pattern: p.pattern,
            glob: p.glob,
            case_sensitive: p.case_sensitive,
            max_results: p.max_results,
            wsl: p.wsl,
            wsl_distro: p.wsl_distro,
        };
        match self.client.fs_search(&req).await {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "Upload a binary or large file from Mac to Windows (D:\\/F:\\) with zstd compression and SHA256 verification.")]
    async fn win_fs_push(&self, Parameters(p): Parameters<FsPushParams>) -> String {
        match self
            .client
            .fs_push(&PathBuf::from(&p.local_path), &p.remote_path)
            .await
        {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "Download a binary or large file from Windows (D:\\/F:\\) to Mac with zstd compression and SHA256 verification.")]
    async fn win_fs_pull(&self, Parameters(p): Parameters<FsPullParams>) -> String {
        match self
            .client
            .fs_pull(&p.remote_path, &PathBuf::from(&p.local_path))
            .await
        {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "Execute a command on Windows via PowerShell (pwsh), cmd, or WSL2 (wsl). All output is privacy-redacted.")]
    async fn win_exec(&self, Parameters(p): Parameters<ExecParams>) -> String {
        let req = ExecRequest {
            command: p.command,
            cwd: p.cwd,
            runtime: parse_runtime(&p.runtime),
            wsl_distro: p.wsl_distro,
            timeout_secs: p.timeout_secs,
        };
        match self.client.exec(&req).await {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "Start a detached background job on Windows/WSL (survives Mac sleep/disconnect; ideal for GPU training/builds).")]
    async fn win_job_start(&self, Parameters(p): Parameters<JobStartParams>) -> String {
        let req = JobStartRequest {
            command: p.command,
            cwd: p.cwd,
            runtime: parse_runtime(&p.runtime),
            wsl_distro: p.wsl_distro,
            name: p.name,
            owner: Some(self.client.owner.clone()),
        };
        match self.client.job_start(&req).await {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "List background jobs on the Windows node.")]
    async fn win_job_list(&self) -> String {
        match self.client.job_list().await {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "Read recent logs of a background job by ID.")]
    async fn win_job_logs(&self, Parameters(p): Parameters<JobIdParams>) -> String {
        match self.client.job_logs(&p.id, p.tail.unwrap_or(200)).await {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "Stop/kill a running background job by ID.")]
    async fn win_job_kill(&self, Parameters(p): Parameters<JobIdParams>) -> String {
        match self.client.job_kill(&p.id).await {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "Query NVIDIA GPU memory, utilization, temperature, and active compute processes.")]
    async fn win_gpu(&self) -> String {
        match self.client.gpu().await {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "List MuMu and Android AVD emulators plus active ADB devices on Windows.")]
    async fn win_emu_list(&self) -> String {
        match self.client.emu_list().await {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "Start a MuMu or Android AVD emulator on Windows and wait until ADB is ready.")]
    async fn win_emu_start(&self, Parameters(p): Parameters<EmuActionParams>) -> String {
        let req = EmuActionRequest {
            kind: parse_emu_kind(&p.kind),
            name: p.name,
            index: p.index,
            headless: p.headless,
            wait_boot: p.wait_boot,
        };
        match self.client.emu_start(&req).await {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "Stop a running MuMu or Android AVD emulator on Windows.")]
    async fn win_emu_stop(&self, Parameters(p): Parameters<EmuActionParams>) -> String {
        let req = EmuActionRequest {
            kind: parse_emu_kind(&p.kind),
            name: p.name,
            index: p.index,
            headless: p.headless,
            wait_boot: false,
        };
        match self.client.emu_stop(&req).await {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "Fast-install a Mac-built APK onto the Windows emulator via SHA256 dedup + zstd compression.")]
    async fn win_emu_install(&self, Parameters(p): Parameters<EmuInstallParams>) -> String {
        match self
            .client
            .emu_install_apk(&PathBuf::from(p.local_apk_path), p.serial.as_deref())
            .await
        {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "Run an ADB subcommand (e.g. shell, logcat, uiautomator, am start) against the active Windows emulator.")]
    async fn win_emu_adb(&self, Parameters(p): Parameters<EmuAdbParams>) -> String {
        let req = EmuAdbRequest {
            serial: p.serial,
            args: p.args,
            timeout_secs: p.timeout_secs,
        };
        match self.client.emu_adb(&req).await {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "Capture a PNG screenshot from the Windows emulator and save it to a local Mac path.")]
    async fn win_emu_screenshot(&self, Parameters(p): Parameters<EmuScreenshotParams>) -> String {
        let dest = PathBuf::from(&p.save_to);
        match self.client.emu_screenshot(p.serial.as_deref(), &dest).await {
            Ok(bytes) => serde_json::json!({
                "ok": true,
                "saved_to": p.save_to,
                "bytes": bytes
            })
            .to_string(),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "Non-blocking, idempotent ADB bridge from Windows emulator to Mac 127.0.0.1:<local_port> + auto `adb connect`. Safe for concurrent agents.")]
    async fn win_emu_attach(&self, Parameters(p): Parameters<EmuAttachParams>) -> String {
        let lp = p.local_port.unwrap_or(self.client.cfg.default_adb_local_port);
        let rp = match p.remote_port {
            Some(port) => port,
            None => match self.client.emu_list().await {
                Ok(list) => list
                    .instances
                    .iter()
                    .find(|i| i.kind == EmulatorKind::Avd && i.running && i.adb_port.is_some())
                    .or_else(|| list.instances.iter().find(|i| i.running && i.adb_port.is_some()))
                    .and_then(|i| i.adb_port)
                    .unwrap_or(5555),
                Err(_) => 5555,
            },
        };
        match self.client.ensure_emu_attach_bg(lp, rp).await {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "Run a read-only disk usage, cache, and large-file audit across Windows drives (C/D/E/F).")]
    async fn win_disk_audit(&self, Parameters(p): Parameters<DiskAuditParams>) -> String {
        let req = DiskAuditRequest {
            drives: p.drives,
            min_large_file_mb: p.min_large_file_mb,
        };
        match self.client.disk_audit(&req).await {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "List all custom user/agent-created CLI modules installed in ~/.config/winbridge/modules/.")]
    async fn win_module_list(&self) -> String {
        let mods = modules::discover_modules(&self.client.cfg.modules_path());
        self.format_redacted(&mods)
    }

    #[tool(description = "Scaffold a new custom CLI module under ~/.config/winbridge/modules/ so agents can extend winbridge.")]
    async fn win_module_scaffold(&self, Parameters(p): Parameters<ModuleScaffoldParams>) -> String {
        match modules::scaffold_module(&self.client.cfg.modules_path(), &p.name, &p.description) {
            Ok((bin, manifest)) => self.format_redacted(&serde_json::json!({
                "ok": true,
                "name": p.name,
                "executable": bin,
                "manifest": manifest
            })),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "Run a custom CLI module from ~/.config/winbridge/modules/ with privacy-redacted output.")]
    async fn win_module_run(&self, Parameters(p): Parameters<ModuleRunParams>) -> String {
        match modules::run_module(
            &self.client.cfg.modules_path(),
            &p.name,
            &p.args,
            &self.client.guard,
        )
        .await
        {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "List all active multi-agent resource leases (emulators, GPU, paths) to avoid conflicts with other agents.")]
    async fn win_lock_list(&self) -> String {
        match self.client.lock_list().await {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "Acquire or renew an exclusive TTL lease on a shared Windows resource (e.g. 'emu:default', 'gpu:0', 'path:f:\\\\dev\\\\proj') before modifying/testing.")]
    async fn win_lock_acquire(&self, Parameters(p): Parameters<LockAcquireParams>) -> String {
        let req = LockAcquireRequest {
            resource: p.resource,
            owner: self.client.owner.clone(),
            ttl_secs: p.ttl_secs,
            reason: p.reason,
        };
        match self.client.lock_acquire(&req).await {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }

    #[tool(description = "Release a previously acquired Windows resource lease when done.")]
    async fn win_lock_release(&self, Parameters(p): Parameters<LockReleaseParams>) -> String {
        let req = LockReleaseRequest {
            resource: p.resource,
            owner: self.client.owner.clone(),
            force: p.force,
        };
        match self.client.lock_release(&req).await {
            Ok(v) => self.format_redacted(&v),
            Err(e) => self.format_err(e),
        }
    }
}

pub async fn run_mcp_stdio(client: BridgeClient) -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "warn".into()),
        )
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();

    let server = WinBridgeMcp { client };
    let service = server.serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}
