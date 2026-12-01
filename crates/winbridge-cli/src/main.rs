mod client;
mod config;
mod mcp_server;
mod modules;

use anyhow::Result;
use clap::{Parser, Subcommand};
use client::BridgeClient;
use config::ClientConfig;
use std::path::PathBuf;
use tokio::process::Command;
use winbridge_core::{
    DiskAuditRequest, EmuActionRequest, EmuAdbRequest, EmulatorKind, ExecRequest, FsEditRequest,
    FsListRequest, FsReadRequest, FsSearchRequest, FsWriteRequest, JobStartRequest,
    LockAcquireRequest, LockReleaseRequest, RuntimeKind,
};

#[derive(Parser)]
#[command(
    name = "winbridge",
    version,
    about = "Privacy-preserving Rust CLI & MCP bridge for remote Windows (GPU, WSL2, AVD/MuMu) development"
)]
struct Cli {
    /// Optional path to config.toml (default ~/.config/winbridge/config.toml)
    #[arg(long, global = true)]
    config: Option<PathBuf>,

    /// Caller identity for multi-agent leases & jobs (defaults to $WINBRIDGE_OWNER)
    #[arg(long, global = true)]
    owner: Option<String>,

    /// Output compact JSON instead of pretty JSON
    #[arg(long, global = true)]
    compact: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Check health and active configuration of the Windows bridge
    Health,
    /// Start standard MCP stdio server (for Antigravity / Claude Code)
    Mcp,
    /// Query NVIDIA GPU telemetry
    Gpu,
    /// File operations on Windows (D:\, F:\) or WSL2
    Fs {
        #[command(subcommand)]
        cmd: FsCommands,
    },
    /// Execute a command on Windows PowerShell/CMD or WSL2
    Exec {
        #[arg(long, default_value = "pwsh")]
        runtime: String,
        #[arg(long)]
        cwd: Option<String>,
        #[arg(long)]
        wsl_distro: Option<String>,
        #[arg(long, default_value_t = 60)]
        timeout: u64,
        command: String,
    },
    /// Shorthand for `exec --runtime wsl`
    Wsl {
        #[arg(long)]
        cwd: Option<String>,
        #[arg(long)]
        distro: Option<String>,
        #[arg(long, default_value_t = 60)]
        timeout: u64,
        command: String,
    },
    /// Manage detached background jobs on Windows/WSL (survives Mac sleep)
    Job {
        #[command(subcommand)]
        cmd: JobCommands,
    },
    /// Manage MuMu & Android AVD emulators, ADB bridge, fast APK install, and scrcpy
    Emu {
        #[command(subcommand)]
        cmd: EmuCommands,
    },
    /// Dynamic loopback TCP port forwarding over the encrypted bridge
    Port {
        #[command(subcommand)]
        cmd: PortCommands,
    },
    /// Read-only disk & cache audit on Windows drives
    Disk {
        #[arg(long)]
        drives: Vec<String>,
        #[arg(long, default_value_t = 500)]
        min_mb: u64,
    },
    /// Manage and run custom extensible CLI modules (~/.config/winbridge/modules)
    Mod {
        #[command(subcommand)]
        cmd: ModCommands,
    },
    /// Multi-agent TTL resource locks/leases (emulators, GPU, paths)
    Lock {
        #[command(subcommand)]
        cmd: LockCommands,
    },
    /// Fallback dispatch for custom CLI modules (`winbridge <module> [args...]`)
    #[command(external_subcommand)]
    External(Vec<String>),
}

#[derive(Subcommand)]
enum FsCommands {
    Read {
        path: String,
        #[arg(long)]
        start: Option<usize>,
        #[arg(long)]
        end: Option<usize>,
        #[arg(long)]
        wsl: bool,
    },
    Write {
        path: String,
        #[arg(long)]
        content: Option<String>,
        #[arg(long)]
        from_file: Option<PathBuf>,
        #[arg(long)]
        append: bool,
        #[arg(long)]
        wsl: bool,
    },
    Edit {
        path: String,
        #[arg(long)]
        target: String,
        #[arg(long)]
        replacement: String,
        #[arg(long)]
        replace_all: bool,
        #[arg(long)]
        wsl: bool,
    },
    Ls {
        path: String,
        #[arg(long, default_value_t = 2)]
        depth: usize,
        #[arg(long)]
        wsl: bool,
    },
    Search {
        path: String,
        pattern: String,
        #[arg(long)]
        glob: Option<String>,
        #[arg(long)]
        case_sensitive: bool,
        #[arg(long, default_value_t = 100)]
        max_results: usize,
        #[arg(long)]
        wsl: bool,
    },
    /// Upload a binary/large file from Mac to Windows (zstd compressed + SHA256)
    Push {
        local_path: PathBuf,
        remote_path: String,
    },
    /// Download a binary/large file from Windows to Mac (zstd compressed + SHA256)
    Pull {
        remote_path: String,
        local_path: PathBuf,
    },
}

#[derive(Subcommand)]
enum JobCommands {
    Start {
        command: String,
        #[arg(long, default_value = "pwsh")]
        runtime: String,
        #[arg(long)]
        cwd: Option<String>,
        #[arg(long)]
        name: Option<String>,
    },
    List,
    Logs {
        id: String,
        #[arg(long, default_value_t = 200)]
        tail: usize,
    },
    Kill {
        id: String,
    },
}

#[derive(Subcommand)]
enum EmuCommands {
    /// List MuMu & Android AVD instances and ADB devices
    List,
    /// Start Android AVD (default, recommended) or MuMu on Windows
    Start {
        #[arg(long, default_value = "avd")]
        kind: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        index: Option<u32>,
        #[arg(long)]
        headless: bool,
        #[arg(long)]
        no_wait: bool,
    },
    /// Stop Android AVD (default) or MuMu on Windows
    Stop {
        #[arg(long, default_value = "avd")]
        kind: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        index: Option<u32>,
    },
    /// Bridge remote emulator ADB port to Mac 127.0.0.1:<local_port> and auto `adb connect`
    Attach {
        /// Remote ADB port on Windows (auto-detected if omitted; AVD defaults to 5555)
        #[arg(long)]
        remote_port: Option<u16>,
        /// Local Mac loopback port (default from config: 15555)
        #[arg(long)]
        local_port: Option<u16>,
        /// Run in detached background mode (idempotent: reuses existing bridge if already bound)
        #[arg(long)]
        bg: bool,
    },
    /// Fast-install a local Mac APK onto the Windows emulator (SHA256 dedup + zstd)
    Install {
        apk: PathBuf,
        #[arg(long)]
        serial: Option<String>,
    },
    /// Run an ADB command on the Windows emulator
    Adb {
        #[arg(long)]
        serial: Option<String>,
        #[arg(trailing_var_arg = true, required = true)]
        args: Vec<String>,
    },
    /// Capture a PNG screenshot from the Windows emulator
    Screenshot {
        #[arg(long, default_value = "/tmp/winbridge-emu.png")]
        out: PathBuf,
        #[arg(long)]
        serial: Option<String>,
    },
    /// Launch local Mac scrcpy window connected to the bridged ADB port
    Screen {
        #[arg(long)]
        local_port: Option<u16>,
        #[arg(long, default_value_t = 1080)]
        max_size: u32,
        #[arg(long, default_value = "2M")]
        bit_rate: String,
        #[arg(long, default_value_t = 30)]
        max_fps: u32,
    },
    /// Set up `adb reverse` so Windows emulator reaches a Mac local port (e.g. local dev server)
    Reverse {
        remote_emu_port: u16,
        mac_local_port: u16,
        #[arg(long)]
        local_adb_port: Option<u16>,
    },
}

#[derive(Subcommand)]
enum PortCommands {
    /// Forward Mac 127.0.0.1:<local_port> -> Windows 127.0.0.1:<remote_port>
    Forward {
        local_port: u16,
        remote_port: u16,
    },
}

#[derive(Subcommand)]
enum ModCommands {
    List,
    Scaffold {
        name: String,
        #[arg(long, default_value = "Custom winbridge CLI module")]
        desc: String,
    },
    Run {
        name: String,
        #[arg(trailing_var_arg = true)]
        args: Vec<String>,
    },
}

#[derive(Subcommand)]
enum LockCommands {
    List,
    Acquire {
        resource: String,
        #[arg(long, default_value_t = 300)]
        ttl: u64,
        #[arg(long)]
        reason: Option<String>,
    },
    Release {
        resource: String,
        #[arg(long)]
        force: bool,
    },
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

fn print_redacted<T: serde::Serialize>(client: &BridgeClient, value: &T, compact: bool) {
    let redacted = client.guard.redact_json(value);
    if compact {
        println!("{}", serde_json::to_string(&redacted).unwrap_or_default());
    } else {
        println!(
            "{}",
            serde_json::to_string_pretty(&redacted).unwrap_or_default()
        );
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let cfg_path = cli.config.unwrap_or_else(ClientConfig::default_config_path);
    let cfg = ClientConfig::load(&cfg_path)?;
    let client = BridgeClient::new(cfg, cli.owner).await?;

    match cli.command {
        Commands::Mcp => {
            mcp_server::run_mcp_stdio(client).await?;
        }
        Commands::Health => {
            let res = client.health().await?;
            print_redacted(&client, &res, cli.compact);
        }
        Commands::Gpu => {
            let res = client.gpu().await?;
            print_redacted(&client, &res, cli.compact);
        }
        Commands::Fs { cmd } => match cmd {
            FsCommands::Read {
                path,
                start,
                end,
                wsl,
            } => {
                let res = client
                    .fs_read(&FsReadRequest {
                        path,
                        start_line: start,
                        end_line: end,
                        wsl,
                        wsl_distro: None,
                    })
                    .await?;
                print_redacted(&client, &res, cli.compact);
            }
            FsCommands::Write {
                path,
                content,
                from_file,
                append,
                wsl,
            } => {
                let body = match (content, from_file) {
                    (Some(c), _) => c,
                    (None, Some(f)) => tokio::fs::read_to_string(f).await?,
                    (None, None) => anyhow::bail!("provide --content or --from-file"),
                };
                let res = client
                    .fs_write(&FsWriteRequest {
                        path,
                        content: body,
                        append,
                        wsl,
                        wsl_distro: None,
                    })
                    .await?;
                print_redacted(&client, &res, cli.compact);
            }
            FsCommands::Edit {
                path,
                target,
                replacement,
                replace_all,
                wsl,
            } => {
                let res = client
                    .fs_edit(&FsEditRequest {
                        path,
                        target,
                        replacement,
                        replace_all,
                        wsl,
                        wsl_distro: None,
                    })
                    .await?;
                print_redacted(&client, &res, cli.compact);
            }
            FsCommands::Ls { path, depth, wsl } => {
                let res = client
                    .fs_list(&FsListRequest {
                        path,
                        max_depth: Some(depth),
                        wsl,
                        wsl_distro: None,
                    })
                    .await?;
                print_redacted(&client, &res, cli.compact);
            }
            FsCommands::Search {
                path,
                pattern,
                glob,
                case_sensitive,
                max_results,
                wsl,
            } => {
                let res = client
                    .fs_search(&FsSearchRequest {
                        path,
                        pattern,
                        glob,
                        case_sensitive,
                        max_results: Some(max_results),
                        wsl,
                        wsl_distro: None,
                    })
                    .await?;
                print_redacted(&client, &res, cli.compact);
            }
            FsCommands::Push {
                local_path,
                remote_path,
            } => {
                let res = client.fs_push(&local_path, &remote_path).await?;
                print_redacted(&client, &res, cli.compact);
            }
            FsCommands::Pull {
                remote_path,
                local_path,
            } => {
                let res = client.fs_pull(&remote_path, &local_path).await?;
                print_redacted(&client, &res, cli.compact);
            }
        },
        Commands::Exec {
            runtime,
            cwd,
            wsl_distro,
            timeout,
            command,
        } => {
            let res = client
                .exec(&ExecRequest {
                    command,
                    cwd,
                    runtime: parse_runtime(&runtime),
                    wsl_distro,
                    timeout_secs: Some(timeout),
                })
                .await?;
            print_redacted(&client, &res, cli.compact);
        }
        Commands::Wsl {
            cwd,
            distro,
            timeout,
            command,
        } => {
            let res = client
                .exec(&ExecRequest {
                    command,
                    cwd,
                    runtime: RuntimeKind::Wsl,
                    wsl_distro: distro,
                    timeout_secs: Some(timeout),
                })
                .await?;
            print_redacted(&client, &res, cli.compact);
        }
        Commands::Job { cmd } => match cmd {
            JobCommands::Start {
                command,
                runtime,
                cwd,
                name,
            } => {
                let res = client
                    .job_start(&JobStartRequest {
                        command,
                        cwd,
                        runtime: parse_runtime(&runtime),
                        wsl_distro: None,
                        name,
                        owner: Some(client.owner.clone()),
                    })
                    .await?;
                print_redacted(&client, &res, cli.compact);
            }
            JobCommands::List => {
                let res = client.job_list().await?;
                print_redacted(&client, &res, cli.compact);
            }
            JobCommands::Logs { id, tail } => {
                let res = client.job_logs(&id, tail).await?;
                print_redacted(&client, &res, cli.compact);
            }
            JobCommands::Kill { id } => {
                let res = client.job_kill(&id).await?;
                print_redacted(&client, &res, cli.compact);
            }
        },
        Commands::Emu { cmd } => match cmd {
            EmuCommands::List => {
                let res = client.emu_list().await?;
                print_redacted(&client, &res, cli.compact);
            }
            EmuCommands::Start {
                kind,
                name,
                index,
                headless,
                no_wait,
            } => {
                let res = client
                    .emu_start(&EmuActionRequest {
                        kind: parse_emu_kind(&kind),
                        name,
                        index,
                        headless,
                        wait_boot: !no_wait,
                    })
                    .await?;
                print_redacted(&client, &res, cli.compact);
            }
            EmuCommands::Stop { kind, name, index } => {
                let res = client
                    .emu_stop(&EmuActionRequest {
                        kind: parse_emu_kind(&kind),
                        name,
                        index,
                        headless: false,
                        wait_boot: false,
                    })
                    .await?;
                print_redacted(&client, &res, cli.compact);
            }
            EmuCommands::Attach {
                remote_port,
                local_port,
                bg,
            } => {
                let lp = local_port.unwrap_or(client.cfg.default_adb_local_port);
                let rp = match remote_port {
                    Some(p) => p,
                    None => {
                        let list = client.emu_list().await?;
                        list.instances
                            .iter()
                            .find(|i| i.kind == EmulatorKind::Avd && i.running && i.adb_port.is_some())
                            .or_else(|| list.instances.iter().find(|i| i.running && i.adb_port.is_some()))
                            .and_then(|i| i.adb_port)
                            .unwrap_or(5555)
                    }
                };
                if bg {
                    let res = client.ensure_emu_attach_bg(lp, rp).await?;
                    print_redacted(&client, &res, cli.compact);
                } else {
                    tokio::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                        let target = format!("127.0.0.1:{}", lp);
                        let _ = Command::new("adb").args(["connect", &target]).status().await;
                        eprintln!("[winbridge] Mac ADB connected to {}", target);
                    });
                    client.serve_tcp_forward(lp, rp).await?;
                }
            }
            EmuCommands::Install { apk, serial } => {
                let res = client.emu_install_apk(&apk, serial.as_deref()).await?;
                print_redacted(&client, &res, cli.compact);
            }
            EmuCommands::Adb { serial, args } => {
                let res = client
                    .emu_adb(&EmuAdbRequest {
                        serial,
                        args,
                        timeout_secs: Some(60),
                    })
                    .await?;
                print_redacted(&client, &res, cli.compact);
            }
            EmuCommands::Screenshot { out, serial } => {
                let bytes = client.emu_screenshot(serial.as_deref(), &out).await?;
                println!(
                    "{}",
                    serde_json::json!({ "ok": true, "saved_to": out, "bytes": bytes })
                );
            }
            EmuCommands::Screen {
                local_port,
                max_size,
                bit_rate,
                max_fps,
            } => {
                let lp = local_port.unwrap_or(client.cfg.default_adb_local_port);
                let serial = format!("127.0.0.1:{}", lp);
                let status = Command::new("scrcpy")
                    .args([
                        "-s",
                        &serial,
                        &format!("--max-size={}", max_size),
                        &format!("--video-bit-rate={}", bit_rate),
                        &format!("--max-fps={}", max_fps),
                    ])
                    .status()
                    .await?;
                if !status.success() {
                    anyhow::bail!("scrcpy exited with non-zero status (ensure `brew install scrcpy` and `winbridge emu attach` is running)");
                }
            }
            EmuCommands::Reverse {
                remote_emu_port,
                mac_local_port,
                local_adb_port,
            } => {
                let lp = local_adb_port.unwrap_or(client.cfg.default_adb_local_port);
                let serial = format!("127.0.0.1:{}", lp);
                let out = Command::new("adb")
                    .args([
                        "-s",
                        &serial,
                        "reverse",
                        &format!("tcp:{}", remote_emu_port),
                        &format!("tcp:{}", mac_local_port),
                    ])
                    .output()
                    .await?;
                println!(
                    "{}",
                    serde_json::json!({
                        "ok": out.status.success(),
                        "serial": serial,
                        "stdout": String::from_utf8_lossy(&out.stdout).trim(),
                        "stderr": String::from_utf8_lossy(&out.stderr).trim()
                    })
                );
            }
        },
        Commands::Port { cmd } => match cmd {
            PortCommands::Forward {
                local_port,
                remote_port,
            } => {
                client.serve_tcp_forward(local_port, remote_port).await?;
            }
        },
        Commands::Disk { drives, min_mb } => {
            let res = client
                .disk_audit(&DiskAuditRequest {
                    drives,
                    min_large_file_mb: min_mb,
                })
                .await?;
            print_redacted(&client, &res, cli.compact);
        }
        Commands::Mod { cmd } => match cmd {
            ModCommands::List => {
                let mods = modules::discover_modules(&client.cfg.modules_path());
                print_redacted(&client, &mods, cli.compact);
            }
            ModCommands::Scaffold { name, desc } => {
                let (bin, manifest) =
                    modules::scaffold_module(&client.cfg.modules_path(), &name, &desc)?;
                print_redacted(
                    &client,
                    &serde_json::json!({
                        "ok": true,
                        "name": name,
                        "executable": bin,
                        "manifest": manifest
                    }),
                    cli.compact,
                );
            }
            ModCommands::Run { name, args } => {
                let res =
                    modules::run_module(&client.cfg.modules_path(), &name, &args, &client.guard)
                        .await?;
                print_redacted(&client, &res, cli.compact);
            }
        },
        Commands::Lock { cmd } => match cmd {
            LockCommands::List => {
                let res = client.lock_list().await?;
                print_redacted(&client, &res, cli.compact);
            }
            LockCommands::Acquire {
                resource,
                ttl,
                reason,
            } => {
                let res = client
                    .lock_acquire(&LockAcquireRequest {
                        resource,
                        owner: client.owner.clone(),
                        ttl_secs: Some(ttl),
                        reason,
                    })
                    .await?;
                print_redacted(&client, &res, cli.compact);
            }
            LockCommands::Release { resource, force } => {
                let res = client
                    .lock_release(&LockReleaseRequest {
                        resource,
                        owner: client.owner.clone(),
                        force,
                    })
                    .await?;
                print_redacted(&client, &res, cli.compact);
            }
        },
        Commands::External(ext) => {
            if ext.is_empty() {
                anyhow::bail!("missing command");
            }
            let name = &ext[0];
            let args = &ext[1..];
            let res =
                modules::run_module(&client.cfg.modules_path(), name, args, &client.guard).await?;
            print_redacted(&client, &res, cli.compact);
        }
    }

    Ok(())
}
