use crate::config::AgentConfig;
use crate::no_window::no_window;
use anyhow::{Context, Result};
use chrono::Utc;
use std::collections::{HashMap, VecDeque};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::oneshot;
use uuid::Uuid;
use winbridge_core::{
    check_command_policy, ExecRequest, ExecResponse, JobInfo, JobLogsResponse, JobStartRequest,
    RuntimeKind,
};

const MAX_FINISHED_JOBS: usize = 100;

struct JobEntry {
    info: JobInfo,
    logs: VecDeque<String>,
    kill_tx: Option<oneshot::Sender<()>>,
}

#[derive(Clone, Default)]
pub struct JobManager {
    jobs: Arc<Mutex<HashMap<String, JobEntry>>>,
}

/// Terminates an entire process tree on Windows via `taskkill /T /F /PID <pid>` so grandchildren
/// (e.g. Robocopy, Python, child shells) never leak as orphan zombies on timeout or job kill.
async fn kill_process_tree(pid: Option<u32>) {
    let Some(p) = pid else { return };
    #[cfg(target_os = "windows")]
    {
        let mut c = Command::new("taskkill.exe");
        no_window(&mut c);
        let _ = c
            .args(["/T", "/F", "/PID", &p.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = Command::new("kill")
            .args(["-9", &p.to_string()])
            .status()
            .await;
    }
}

fn build_command(
    cfg: &AgentConfig,
    runtime: RuntimeKind,
    command: &str,
    cwd: Option<&str>,
    wsl_distro: Option<&str>,
) -> Result<Command> {
    check_command_policy(command).map_err(|e| anyhow::anyhow!(e))?;

    match runtime {
        RuntimeKind::Pwsh => {
            let mut cmd = Command::new("powershell.exe");
            no_window(&mut cmd);
            let full = format!(
                "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; $OutputEncoding = [System.Text.Encoding]::UTF8; {}",
                command
            );
            cmd.args(["-NoProfile", "-NonInteractive", "-Command", &full]);
            if let Some(dir) = cwd {
                let p = cfg.is_windows_path_allowed(dir)?;
                cmd.current_dir(p);
            }
            Ok(cmd)
        }
        RuntimeKind::Cmd => {
            let mut cmd = Command::new("cmd.exe");
            no_window(&mut cmd);
            cmd.args(["/C", &format!("chcp 65001 >nul && {}", command)]);
            if let Some(dir) = cwd {
                let p = cfg.is_windows_path_allowed(dir)?;
                cmd.current_dir(p);
            }
            Ok(cmd)
        }
        RuntimeKind::Wsl => {
            let distro = wsl_distro.unwrap_or(&cfg.wsl_default_distro);
            let mut cmd = Command::new("wsl.exe");
            no_window(&mut cmd);
            let wrapped = if let Some(dir) = cwd {
                let clean = cfg.is_wsl_path_allowed(dir)?;
                format!("cd '{}' && {}", clean.replace('\'', "'\\''"), command)
            } else {
                command.to_string()
            };
            cmd.args(["-d", distro, "--", "bash", "-lc", &wrapped]);
            Ok(cmd)
        }
    }
}

pub async fn exec_command(cfg: &AgentConfig, req: ExecRequest) -> Result<ExecResponse> {
    let start = Instant::now();
    let timeout_secs = req.timeout_secs.unwrap_or(60).min(600);
    let mut cmd = build_command(
        cfg,
        req.runtime,
        &req.command,
        req.cwd.as_deref(),
        req.wsl_distro.as_deref(),
    )?;
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = cmd.spawn().context("failed to spawn process")?;
    let child_pid = child.id();
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();

    let out_buf = Arc::new(Mutex::new(Vec::<u8>::new()));
    let err_buf = Arc::new(Mutex::new(Vec::<u8>::new()));

    let out_b = out_buf.clone();
    let out_task = tokio::spawn(async move {
        if let Some(ref mut s) = stdout_pipe {
            let mut chunk = [0u8; 8192];
            while let Ok(n) = tokio::io::AsyncReadExt::read(s, &mut chunk).await {
                if n == 0 {
                    break;
                }
                let mut g = out_b.lock().unwrap();
                if g.len() < 4 * 1024 * 1024 {
                    g.extend_from_slice(&chunk[..n]);
                }
            }
        }
    });
    let err_b = err_buf.clone();
    let err_task = tokio::spawn(async move {
        if let Some(ref mut s) = stderr_pipe {
            let mut chunk = [0u8; 8192];
            while let Ok(n) = tokio::io::AsyncReadExt::read(s, &mut chunk).await {
                if n == 0 {
                    break;
                }
                let mut g = err_b.lock().unwrap();
                if g.len() < 2 * 1024 * 1024 {
                    g.extend_from_slice(&chunk[..n]);
                }
            }
        }
    });

    let wait_res = tokio::time::timeout(Duration::from_secs(timeout_secs), child.wait()).await;
    let (exit_code, timed_out) = match wait_res {
        Ok(Ok(status)) => (status.code().unwrap_or(-1), false),
        Ok(Err(e)) => {
            kill_process_tree(child_pid).await;
            return Err(e.into());
        }
        Err(_) => {
            // Kill the ENTIRE Windows process tree so no grandchild leaks!
            kill_process_tree(child_pid).await;
            let _ = child.kill().await;
            (-1, true)
        }
    };

    // Bounded pipe drain (600ms) so detached background daemons (e.g. adb fork-server)
    // inheriting stdout/stderr pipe handles NEVER hang `winbridge exec`!
    let _ = tokio::time::timeout(Duration::from_millis(600), out_task).await;
    let _ = tokio::time::timeout(Duration::from_millis(600), err_task).await;

    let stdout = String::from_utf8_lossy(&out_buf.lock().unwrap()).into_owned();
    let stderr = String::from_utf8_lossy(&err_buf.lock().unwrap()).into_owned();

    Ok(ExecResponse {
        exit_code,
        stdout,
        stderr,
        duration_ms: start.elapsed().as_millis() as u64,
        timed_out,
    })
}

/// Fast memory telemetry for `/v1/health` (returns (free_ram_gb, total_ram_gb)).
pub async fn query_ram_gb() -> (Option<f64>, Option<f64>) {
    #[cfg(target_os = "windows")]
    {
        let mut c = Command::new("powershell.exe");
        no_window(&mut c);
        c.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "$o=Get-CimInstance Win32_OperatingSystem; Write-Output \"$($o.FreePhysicalMemory),$($o.TotalVisibleMemorySize)\"",
        ]);
        if let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(3), c.output()).await {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if let Some((f, t)) = s.split_once(',') {
                let free_kb = f.trim().parse::<f64>().ok();
                let total_kb = t.trim().parse::<f64>().ok();
                return (
                    free_kb.map(|v| (v / 1048576.0 * 100.0).round() / 100.0),
                    total_kb.map(|v| (v / 1048576.0 * 100.0).round() / 100.0),
                );
            }
        }
        (None, None)
    }
    #[cfg(not(target_os = "windows"))]
    {
        (None, None)
    }
}

impl JobManager {
    fn evict_old_finished(map: &mut HashMap<String, JobEntry>) {
        let mut finished: Vec<(String, String)> = map
            .iter()
            .filter(|(_, e)| e.info.status != "running")
            .map(|(k, e)| (k.clone(), e.info.started_at.clone()))
            .collect();
        if finished.len() > MAX_FINISHED_JOBS {
            finished.sort_by(|a, b| a.1.cmp(&b.1));
            let to_remove = finished.len() - MAX_FINISHED_JOBS;
            for (k, _) in finished.into_iter().take(to_remove) {
                map.remove(&k);
            }
        }
    }

    pub async fn start_job(&self, cfg: &AgentConfig, req: JobStartRequest) -> Result<JobInfo> {
        let mut cmd = build_command(
            cfg,
            req.runtime,
            &req.command,
            req.cwd.as_deref(),
            req.wsl_distro.as_deref(),
        )?;
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

        let mut child = cmd.spawn().context("failed to spawn background job")?;
        let child_pid = child.id();
        let id = Uuid::new_v4().to_string()[..8].to_string();
        let name = req.name.unwrap_or_else(|| format!("job-{}", id));
        let owner = req.owner.unwrap_or_else(|| "unknown".to_string());
        let info = JobInfo {
            id: id.clone(),
            name,
            owner,
            runtime: req.runtime,
            status: "running".to_string(),
            exit_code: None,
            started_at: Utc::now().to_rfc3339(),
            finished_at: None,
        };

        let (kill_tx, mut kill_rx) = oneshot::channel();
        {
            let mut guard = self.jobs.lock().unwrap();
            Self::evict_old_finished(&mut guard);
            guard.insert(
                id.clone(),
                JobEntry {
                    info: info.clone(),
                    logs: VecDeque::with_capacity(512),
                    kill_tx: Some(kill_tx),
                },
            );
        }

        let jobs_arc = self.jobs.clone();
        let job_id = id.clone();

        if let Some(stdout) = child.stdout.take() {
            let jobs = jobs_arc.clone();
            let jid = job_id.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stdout).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    push_log(&jobs, &jid, format!("[out] {}", line));
                }
            });
        }
        if let Some(stderr) = child.stderr.take() {
            let jobs = jobs_arc.clone();
            let jid = job_id.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    push_log(&jobs, &jid, format!("[err] {}", line));
                }
            });
        }

        tokio::spawn(async move {
            let (status_str, exit_code) = tokio::select! {
                res = child.wait() => {
                    match res {
                        Ok(st) => (if st.success() { "done" } else { "failed" }.to_string(), st.code()),
                        Err(_) => ("error".to_string(), Some(-1)),
                    }
                }
                _ = &mut kill_rx => {
                    kill_process_tree(child_pid).await;
                    let _ = child.kill().await;
                    ("killed".to_string(), Some(-9))
                }
            };
            let mut guard = jobs_arc.lock().unwrap();
            if let Some(entry) = guard.get_mut(&job_id) {
                entry.info.status = status_str;
                entry.info.exit_code = exit_code;
                entry.info.finished_at = Some(Utc::now().to_rfc3339());
                entry.kill_tx = None;
            }
            Self::evict_old_finished(&mut guard);
        });

        Ok(info)
    }

    pub fn active_count(&self) -> usize {
        let guard = self.jobs.lock().unwrap();
        guard
            .values()
            .filter(|e| e.info.status == "running")
            .count()
    }

    pub fn list_jobs(&self) -> Vec<JobInfo> {
        let guard = self.jobs.lock().unwrap();
        let mut list: Vec<JobInfo> = guard.values().map(|e| e.info.clone()).collect();
        list.sort_by(|a, b| b.started_at.cmp(&a.started_at));
        list
    }

    pub fn get_logs(&self, id: &str, tail: usize) -> Result<JobLogsResponse> {
        let guard = self.jobs.lock().unwrap();
        let entry = guard
            .get(id)
            .ok_or_else(|| anyhow::anyhow!("job `{}` not found", id))?;
        let skip = entry.logs.len().saturating_sub(tail);
        let logs = entry
            .logs
            .iter()
            .skip(skip)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        Ok(JobLogsResponse {
            job: entry.info.clone(),
            logs,
        })
    }

    pub fn kill_job(&self, id: &str) -> Result<JobInfo> {
        let mut guard = self.jobs.lock().unwrap();
        let entry = guard
            .get_mut(id)
            .ok_or_else(|| anyhow::anyhow!("job `{}` not found", id))?;
        if let Some(tx) = entry.kill_tx.take() {
            let _ = tx.send(());
        }
        Ok(entry.info.clone())
    }
}

fn push_log(jobs: &Arc<Mutex<HashMap<String, JobEntry>>>, id: &str, line: String) {
    let mut guard = jobs.lock().unwrap();
    if let Some(entry) = guard.get_mut(id) {
        if entry.logs.len() >= 2000 {
            entry.logs.pop_front();
        }
        entry.logs.push_back(line);
    }
}
