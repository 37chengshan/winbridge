use crate::no_window::no_window;
use anyhow::{Context, Result};
use tokio::process::Command;
use winbridge_core::{GpuInfo, GpuResponse};

pub async fn query_gpu() -> Result<GpuResponse> {
    let mut c1 = Command::new("nvidia-smi");
    no_window(&mut c1);
    let out = c1
        .args([
            "--query-gpu=name,memory.used,memory.total,utilization.gpu,temperature.gpu,driver_version",
            "--format=csv,noheader,nounits",
        ])
        .output()
        .await
        .context("failed to invoke nvidia-smi")?;

    let mut gpus = Vec::new();
    let stdout = String::from_utf8_lossy(&out.stdout);
    for line in stdout.lines() {
        let parts: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
        if parts.len() >= 6 {
            gpus.push(GpuInfo {
                name: parts[0].to_string(),
                memory_used_mib: parts[1].parse().unwrap_or(0),
                memory_total_mib: parts[2].parse().unwrap_or(0),
                utilization_pct: parts[3].parse().unwrap_or(0),
                temperature_c: parts[4].parse().unwrap_or(0),
                driver_version: parts[5].to_string(),
            });
        }
    }

    let mut c2 = Command::new("nvidia-smi");
    no_window(&mut c2);
    let proc_out = c2
        .args([
            "--query-compute-apps=pid,process_name,used_memory",
            "--format=csv,noheader",
        ])
        .output()
        .await
        .ok();
    let mut processes = Vec::new();
    if let Some(po) = proc_out {
        for line in String::from_utf8_lossy(&po.stdout).lines() {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                processes.push(trimmed.to_string());
            }
        }
    }

    Ok(GpuResponse { gpus, processes })
}
