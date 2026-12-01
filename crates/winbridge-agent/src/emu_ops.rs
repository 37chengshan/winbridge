use crate::config::AgentConfig;
use crate::no_window::no_window;
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::process::Command;
use winbridge_core::{
    EmuActionRequest, EmuActionResponse, EmuAdbRequest, EmuInstallResponse, EmuListResponse,
    EmulatorInstance, EmulatorKind, ExecResponse,
};

fn resolve_adb(cfg: &AgentConfig) -> PathBuf {
    if let Some(ref sdk) = cfg.android_sdk_path {
        let p = Path::new(sdk).join("platform-tools").join("adb.exe");
        if p.exists() {
            return p;
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let p = Path::new(&local)
            .join("Android")
            .join("Sdk")
            .join("platform-tools")
            .join("adb.exe");
        if p.exists() {
            return p;
        }
    }
    PathBuf::from("adb")
}

fn resolve_avd_emulator(cfg: &AgentConfig) -> PathBuf {
    if let Some(ref sdk) = cfg.android_sdk_path {
        let p = Path::new(sdk).join("emulator").join("emulator.exe");
        if p.exists() {
            return p;
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let p = Path::new(&local)
            .join("Android")
            .join("Sdk")
            .join("emulator")
            .join("emulator.exe");
        if p.exists() {
            return p;
        }
    }
    PathBuf::from("emulator")
}

fn resolve_mumu_manager(cfg: &AgentConfig) -> Option<PathBuf> {
    if let Some(ref p) = cfg.mumu_manager_path {
        let pb = PathBuf::from(p);
        if pb.exists() {
            return Some(pb);
        }
    }
    let candidates = [
        r"D:\Program Files\Netease\MuMu\nx_main\MuMuManager.exe",
        r"D:\Program Files\Netease\MuMuPlayer-12.0\shell\MuMuManager.exe",
        r"D:\Program Files\Netease\MuMu\shell\MuMuManager.exe",
        r"C:\Program Files\Netease\MuMu\nx_main\MuMuManager.exe",
        r"C:\Program Files\Netease\MuMuPlayer-12.0\shell\MuMuManager.exe",
    ];
    for c in candidates {
        let pb = PathBuf::from(c);
        if pb.exists() {
            return Some(pb);
        }
    }
    // Shallow scan under D:\Program Files\Netease\MuMu if present
    let base = Path::new(r"D:\Program Files\Netease\MuMu");
    if base.exists() {
        for entry in walkdir::WalkDir::new(base).max_depth(4).into_iter().flatten() {
            if entry
                .file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case("MuMuManager.exe")
            {
                return Some(entry.into_path());
            }
        }
    }
    None
}

fn apply_android_env(cfg: &AgentConfig, cmd: &mut Command) {
    if let Some(ref sdk) = cfg.android_sdk_path {
        cmd.env("ANDROID_HOME", sdk);
        cmd.env("ANDROID_SDK_ROOT", sdk);
    }
    if let Some(ref home) = cfg.android_user_home {
        cmd.env("ANDROID_USER_HOME", home);
    }
}

async fn adb_devices(cfg: &AgentConfig) -> Vec<String> {
    let adb = resolve_adb(cfg);
    let mut c = Command::new(adb);
    no_window(&mut c);
    apply_android_env(cfg, &mut c);
    let Ok(out) = c.arg("devices").output().await else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .skip(1)
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

pub async fn emu_list(cfg: &AgentConfig) -> Result<EmuListResponse> {
    let mut instances = Vec::new();

    // 1. Query Android AVDs FIRST (preferred standard phone emulator)
    let emu_bin = resolve_avd_emulator(cfg);
    let devices = adb_devices(cfg).await;
    let mut c_avd = Command::new(&emu_bin);
    no_window(&mut c_avd);
    apply_android_env(cfg, &mut c_avd);
    if let Ok(out) = c_avd.arg("-list-avds").output().await {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let name = line.trim();
            if name.is_empty() || name.starts_with("INFO") || name.starts_with("WARNING") {
                continue;
            }
            let running_serial = devices
                .iter()
                .find(|d| d.starts_with("emulator-") && d.contains("device"))
                .and_then(|d| d.split_whitespace().next())
                .map(|s| s.to_string());
            let adb_port = running_serial
                .as_deref()
                .and_then(|s| s.strip_prefix("emulator-"))
                .and_then(|n| n.parse::<u16>().ok())
                .map(|console| console + 1);
            instances.push(EmulatorInstance {
                kind: EmulatorKind::Avd,
                name: name.to_string(),
                index: None,
                running: running_serial.is_some(),
                adb_port,
                adb_serial: running_serial,
            });
        }
    }

    // 2. Query MuMu instances via MuMuManager.exe info -v all (legacy/optional)
    if let Some(mgr) = resolve_mumu_manager(cfg) {
        let mut c_mumu = Command::new(&mgr);
        no_window(&mut c_mumu);
        if let Ok(out) = c_mumu.args(["info", "-v", "all"]).output().await {
            let text = String::from_utf8_lossy(&out.stdout);
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
                parse_mumu_json(&val, &mut instances);
            }
        }
    }

    Ok(EmuListResponse {
        instances,
        adb_devices: devices,
    })
}

fn parse_mumu_json(val: &serde_json::Value, out: &mut Vec<EmulatorInstance>) {
    let push_obj = |obj: &serde_json::Map<String, serde_json::Value>, out: &mut Vec<EmulatorInstance>| {
        let name = obj
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("MuMu-0")
            .to_string();
        let index = obj
            .get("index")
            .and_then(|v| v.as_u64())
            .or_else(|| obj.get("index").and_then(|v| v.as_str()).and_then(|s| s.parse().ok()))
            .map(|n| n as u32);
        let running = obj
            .get("is_process_started")
            .and_then(|v| v.as_bool())
            .or_else(|| obj.get("player_state").and_then(|v| v.as_str()).map(|s| s == "start_finished"))
            .unwrap_or(false);
        let adb_port = obj
            .get("adb_port")
            .and_then(|v| v.as_u64())
            .map(|p| p as u16)
            .or_else(|| index.map(|i| 16384 + (i as u16) * 32));
        let adb_serial = adb_port.map(|p| format!("127.0.0.1:{}", p));
        out.push(EmulatorInstance {
            kind: EmulatorKind::Mumu,
            name,
            index,
            running,
            adb_port,
            adb_serial,
        });
    };

    if let Some(map) = val.as_object() {
        if map.contains_key("name") || map.contains_key("adb_port") {
            push_obj(map, out);
        } else {
            for (_k, v) in map {
                if let Some(sub) = v.as_object() {
                    push_obj(sub, out);
                }
            }
        }
    }
}

pub async fn emu_start(cfg: &AgentConfig, req: EmuActionRequest) -> Result<EmuActionResponse> {
    let adb = resolve_adb(cfg);
    match req.kind {
        EmulatorKind::Mumu => {
            let mgr = resolve_mumu_manager(cfg)
                .ok_or_else(|| anyhow::anyhow!("MuMuManager.exe not found; set mumu_manager_path in agent.toml"))?;
            let idx = req.index.unwrap_or(0);
            let idx_str = idx.to_string();
            let mut c_launch = Command::new(&mgr);
            no_window(&mut c_launch);
            let _ = c_launch
                .args(["control", "-v", &idx_str, "launch"])
                .output()
                .await
                .context("failed to launch MuMu instance")?;

            let mut port = 16384 + (idx as u16) * 32;
            let mut booted = false;
            if req.wait_boot {
                for _ in 0..12 {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    let mut c_info = Command::new(&mgr);
                    no_window(&mut c_info);
                    if let Ok(out) = c_info.args(["info", "-v", &idx_str]).output().await {
                        if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&out.stdout) {
                            if let Some(p) = val.get("adb_port").and_then(|v| v.as_u64()) {
                                port = p as u16;
                            }
                            if val
                                .get("is_android_started")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false)
                            {
                                booted = true;
                                break;
                            }
                        }
                    }
                    let serial = format!("127.0.0.1:{}", port);
                    let mut c_conn = Command::new(&adb);
                    no_window(&mut c_conn);
                    let _ = c_conn.args(["connect", &serial]).output().await;
                    if is_boot_completed(&adb, &serial).await {
                        booted = true;
                        break;
                    }
                }
            }
            let serial = format!("127.0.0.1:{}", port);
            let mut c_conn2 = Command::new(&adb);
            no_window(&mut c_conn2);
            let _ = c_conn2.args(["connect", &serial]).output().await;
            Ok(EmuActionResponse {
                ok: true,
                message: format!(
                    "MuMu instance #{} {} on local ADB port {}",
                    idx,
                    if booted { "ready" } else { "launched (still booting; re-check emu_list in a few seconds)" },
                    port
                ),
                adb_port: Some(port),
                adb_serial: Some(serial),
            })
        }
        EmulatorKind::Avd => {
            let emu_bin = resolve_avd_emulator(cfg);
            let avd_name = match req.name {
                Some(n) if !n.trim().is_empty() => n,
                _ => {
                    let list = emu_list(cfg).await?;
                    list.instances
                        .into_iter()
                        .find(|i| i.kind == EmulatorKind::Avd)
                        .map(|i| i.name)
                        .ok_or_else(|| anyhow::anyhow!("No Android AVD found; create one with avdmanager"))?
                }
            };
            let mut cmd = Command::new(&emu_bin);
            no_window(&mut cmd);
            apply_android_env(cfg, &mut cmd);
            cmd.args(["-avd", &avd_name, "-no-snapshot-save", "-gpu", "host"]);
            if req.headless {
                cmd.arg("-no-window");
            }
            cmd.stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            let _child = cmd.spawn().context("failed to spawn Android AVD emulator")?;

            let mut serial = "emulator-5554".to_string();
            let mut port = 5555u16;
            let mut booted = false;
            if req.wait_boot {
                for _ in 0..5 {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    let devs = adb_devices(cfg).await;
                    if let Some(d) = devs
                        .iter()
                        .find(|l| l.starts_with("emulator-") && l.contains("device"))
                    {
                        if let Some(s) = d.split_whitespace().next() {
                            serial = s.to_string();
                            if let Some(cport) = s.strip_prefix("emulator-").and_then(|n| n.parse::<u16>().ok()) {
                                port = cport + 1;
                            }
                            if is_boot_completed(&adb, &serial).await {
                                booted = true;
                                break;
                            }
                        }
                    }
                }
            }
            Ok(EmuActionResponse {
                ok: true,
                message: format!(
                    "AVD `{}` {} ({} / adb port {})",
                    avd_name,
                    if booted { "ready" } else { "launched (still booting; poll emu_list/adb shortly)" },
                    serial,
                    port
                ),
                adb_port: Some(port),
                adb_serial: Some(serial),
            })
        }
    }
}

pub async fn emu_stop(cfg: &AgentConfig, req: EmuActionRequest) -> Result<EmuActionResponse> {
    let adb = resolve_adb(cfg);
    match req.kind {
        EmulatorKind::Mumu => {
            let mgr = resolve_mumu_manager(cfg)
                .ok_or_else(|| anyhow::anyhow!("MuMuManager.exe not found"))?;
            let idx = req.index.unwrap_or(0).to_string();
            let mut c = Command::new(&mgr);
            no_window(&mut c);
            let out = c
                .args(["control", "-v", &idx, "shutdown"])
                .output()
                .await?;
            Ok(EmuActionResponse {
                ok: out.status.success(),
                message: format!("MuMu instance #{} shutdown requested", idx),
                adb_port: None,
                adb_serial: None,
            })
        }
        EmulatorKind::Avd => {
            let serial = req.name.unwrap_or_else(|| "emulator-5554".to_string());
            let mut c = Command::new(&adb);
            no_window(&mut c);
            let out = c
                .args(["-s", &serial, "emu", "kill"])
                .output()
                .await?;
            Ok(EmuActionResponse {
                ok: out.status.success(),
                message: format!("AVD `{}` stop requested", serial),
                adb_port: None,
                adb_serial: None,
            })
        }
    }
}

async fn is_boot_completed(adb: &Path, serial: &str) -> bool {
    let mut c = Command::new(adb);
    no_window(&mut c);
    let Ok(out) = c
        .args(["-s", serial, "shell", "getprop", "sys.boot_completed"])
        .output()
        .await
    else {
        return false;
    };
    String::from_utf8_lossy(&out.stdout).trim() == "1"
}

pub async fn resolve_active_serial(cfg: &AgentConfig, explicit: Option<&str>) -> Result<String> {
    if let Some(s) = explicit {
        if !s.trim().is_empty() {
            return Ok(s.to_string());
        }
    }
    let devs = adb_devices(cfg).await;
    // Prefer official Android AVD (emulator-5554, etc.) over MuMu
    if let Some(avd) = devs
        .iter()
        .find(|d| d.starts_with("emulator-") && d.ends_with("device"))
        .and_then(|d| d.split_whitespace().next())
    {
        return Ok(avd.to_string());
    }
    if let Some(first) = devs
        .iter()
        .find(|d| d.ends_with("device"))
        .and_then(|d| d.split_whitespace().next())
    {
        return Ok(first.to_string());
    }
    anyhow::bail!("no active ADB emulator found; start an official Android AVD first via `emu start --kind avd`")
}

pub async fn emu_install_zstd_apk(
    cfg: &AgentConfig,
    compressed_body: Vec<u8>,
    expected_sha256: Option<String>,
    serial: Option<String>,
) -> Result<EmuInstallResponse> {
    let target_serial = resolve_active_serial(cfg, serial.as_deref()).await?;
    let cache_dir = PathBuf::from(&cfg.apk_cache_dir);
    std::fs::create_dir_all(&cache_dir)?;

    let (apk_path, sha_hex, cached) = if compressed_body.is_empty() {
        let hash = expected_sha256
            .ok_or_else(|| anyhow::anyhow!("empty body requires x-apk-sha256 header"))?;
        let p = cache_dir.join(format!("{}.apk", hash));
        if !p.exists() {
            anyhow::bail!("CACHE_MISS");
        }
        (p, hash, true)
    } else {
        let raw_apk = tokio::task::spawn_blocking(move || zstd::decode_all(&compressed_body[..]))
            .await??;
        let mut hasher = Sha256::new();
        hasher.update(&raw_apk);
        let hash = hex::encode(hasher.finalize());
        let p = cache_dir.join(format!("{}.apk", hash));
        tokio::fs::write(&p, &raw_apk).await?;
        (p, hash, false)
    };

    let adb = resolve_adb(cfg);
    let mut c_inst = Command::new(&adb);
    no_window(&mut c_inst);
    apply_android_env(cfg, &mut c_inst);
    let out = c_inst
        .args([
            "-s",
            &target_serial,
            "install",
            "-r",
            "-t",
            apk_path.to_string_lossy().as_ref(),
        ])
        .output()
        .await
        .context("failed to run adb install")?;

    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
    .trim()
    .to_string();

    Ok(EmuInstallResponse {
        ok: out.status.success(),
        cached,
        sha256: sha_hex,
        adb_serial: target_serial,
        output: combined,
    })
}

pub async fn emu_adb_exec(cfg: &AgentConfig, req: EmuAdbRequest) -> Result<ExecResponse> {
    let start = std::time::Instant::now();
    let serial = resolve_active_serial(cfg, req.serial.as_deref()).await?;
    let adb = resolve_adb(cfg);
    let timeout = Duration::from_secs(req.timeout_secs.unwrap_or(30).min(180));

    let mut cmd = Command::new(&adb);
    no_window(&mut cmd);
    apply_android_env(cfg, &mut cmd);
    cmd.args(["-s", &serial]).args(&req.args);
    let res = tokio::time::timeout(timeout, cmd.output()).await;
    match res {
        Ok(Ok(out)) => Ok(ExecResponse {
            exit_code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            duration_ms: start.elapsed().as_millis() as u64,
            timed_out: false,
        }),
        Ok(Err(e)) => Err(e.into()),
        Err(_) => Ok(ExecResponse {
            exit_code: -1,
            stdout: String::new(),
            stderr: "adb command timed out".to_string(),
            duration_ms: start.elapsed().as_millis() as u64,
            timed_out: true,
        }),
    }
}

pub async fn emu_screenshot_png(cfg: &AgentConfig, serial: Option<String>) -> Result<Vec<u8>> {
    let target = resolve_active_serial(cfg, serial.as_deref()).await?;
    let adb = resolve_adb(cfg);
    let mut c = Command::new(&adb);
    no_window(&mut c);
    apply_android_env(cfg, &mut c);
    let out = c
        .args(["-s", &target, "exec-out", "screencap", "-p"])
        .output()
        .await
        .context("failed to run adb screencap")?;
    if !out.status.success() || out.stdout.is_empty() {
        anyhow::bail!(
            "screencap failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(out.stdout)
}
