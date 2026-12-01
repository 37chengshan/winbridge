use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use tokio::process::Command;
use winbridge_core::PrivacyGuard;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModuleManifest {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub usage: String,
    #[serde(default)]
    pub executable: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModuleRunResult {
    pub module: String,
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

pub fn discover_modules(dir: &Path) -> Vec<ModuleManifest> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return out;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let fname = entry.file_name().to_string_lossy().to_string();
        if let Some(mod_name) = fname.strip_prefix("winbridge-") {
            if mod_name.is_empty() || mod_name.ends_with(".json") {
                continue;
            }
            let manifest_path = dir.join(format!("{}.json", mod_name));
            let (description, usage) = if let Ok(raw) = fs::read_to_string(&manifest_path) {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
                    (
                        v.get("description")
                            .and_then(|s| s.as_str())
                            .unwrap_or("Custom winbridge CLI module")
                            .to_string(),
                        v.get("usage")
                            .and_then(|s| s.as_str())
                            .unwrap_or("")
                            .to_string(),
                    )
                } else {
                    ("Custom winbridge CLI module".to_string(), String::new())
                }
            } else {
                ("Custom winbridge CLI module".to_string(), String::new())
            };

            out.push(ModuleManifest {
                name: mod_name.to_string(),
                description,
                usage,
                executable: path.to_string_lossy().into_owned(),
            });
        }
    }

    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn scaffold_module(dir: &Path, name: &str, description: &str) -> Result<(PathBuf, PathBuf)> {
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        || name.is_empty()
    {
        anyhow::bail!("module name must be lowercase [a-z0-9-_]+");
    }
    fs::create_dir_all(dir)?;

    let bin_path = dir.join(format!("winbridge-{}", name));
    let manifest_path = dir.join(format!("{}.json", name));

    let script = format!(
        r#"#!/usr/bin/env bash
set -euo pipefail
# Custom winbridge module: {name}
# Available env vars:
#   WINBRIDGE_BIN          - path to the main winbridge CLI binary
#   WINBRIDGE_MODULES_DIR  - directory containing custom modules
#
# Example: invoke Windows/WSL/emulator via "$WINBRIDGE_BIN"
#   "$WINBRIDGE_BIN" health

echo "[module:{name}] args: $*"
"$WINBRIDGE_BIN" health
"#
    );
    fs::write(&bin_path, script)?;
    let mut perms = fs::metadata(&bin_path)?.permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&bin_path, perms)?;

    let manifest = serde_json::json!({
        "name": name,
        "description": description,
        "usage": format!("winbridge {} [args...]", name),
    });
    fs::write(&manifest_path, serde_json::to_string_pretty(&manifest)?)?;

    Ok((bin_path, manifest_path))
}

pub async fn run_module(
    dir: &Path,
    name: &str,
    args: &[String],
    guard: &PrivacyGuard,
) -> Result<ModuleRunResult> {
    let bin_path = dir.join(format!("winbridge-{}", name));
    if !bin_path.exists() {
        anyhow::bail!(
            "custom module `{}` not found in {}. Use `winbridge mod list` or `winbridge mod scaffold {}`.",
            name,
            dir.display(),
            name
        );
    }

    let current_exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("winbridge"));
    let out = Command::new(&bin_path)
        .args(args)
        .env("WINBRIDGE_BIN", current_exe)
        .env("WINBRIDGE_MODULES_DIR", dir)
        .output()
        .await
        .with_context(|| format!("failed to execute custom module `{}`", name))?;

    Ok(ModuleRunResult {
        module: name.to_string(),
        exit_code: out.status.code().unwrap_or(-1),
        stdout: guard.redact(&String::from_utf8_lossy(&out.stdout)),
        stderr: guard.redact(&String::from_utf8_lossy(&out.stderr)),
    })
}
