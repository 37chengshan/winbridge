use crate::config::ClientConfig;
use anyhow::{Context, Result};
use futures_util::{SinkExt, StreamExt};
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use serde::de::DeserializeOwned;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};
use winbridge_core::{
    ApiError, DiskAuditRequest, DiskAuditResponse, EmuActionRequest, EmuActionResponse,
    EmuAdbRequest, EmuInstallResponse, EmuListResponse, ExecRequest, ExecResponse,
    FsBinaryTransferResponse, FsEditRequest, FsEditResponse, FsListRequest, FsListResponse,
    FsReadRequest, FsReadResponse, FsSearchRequest, FsSearchResponse, FsWriteRequest,
    FsWriteResponse, GpuResponse, HealthResponse, JobInfo, JobLogsResponse, JobStartRequest,
    LockAcquireRequest, LockInfo, LockReleaseRequest, PrivacyGuard,
};

#[derive(Clone)]
pub struct BridgeClient {
    pub cfg: ClientConfig,
    pub guard: PrivacyGuard,
    pub owner: String,
    active_endpoint: String,
    http: reqwest::Client,
}

impl BridgeClient {
    pub async fn new(cfg: ClientConfig, owner_override: Option<String>) -> Result<Self> {
        let owner = owner_override
            .or_else(|| std::env::var("WINBRIDGE_OWNER").ok())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("cli-{}", std::process::id()));
        let mut headers = HeaderMap::new();
        let val = HeaderValue::from_str(&format!("Bearer {}", cfg.auth_token))
            .context("invalid auth_token header value")?;
        headers.insert(AUTHORIZATION, val);
        if let Ok(ov) = HeaderValue::from_str(&owner) {
            headers.insert("x-winbridge-owner", ov);
        }
        let http = reqwest::Client::builder()
            .no_proxy()
            .default_headers(headers)
            .timeout(Duration::from_secs(600))
            .build()?;
        let guard = cfg.privacy_guard();

        // Multi-endpoint racing / failover when `endpoints` has >= 2 entries
        let active_endpoint = if cfg.endpoints.len() >= 2 {
            select_fastest_endpoint(&http, &cfg.endpoints, &cfg.endpoint).await
        } else if cfg.endpoints.len() == 1 {
            cfg.endpoints[0].clone()
        } else {
            cfg.endpoint.clone()
        };

        Ok(Self {
            cfg,
            guard,
            owner,
            active_endpoint,
            http,
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.active_endpoint.trim_end_matches('/'), path)
    }

    async fn decode_resp<T: DeserializeOwned>(&self, resp: reqwest::Response) -> Result<T> {
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            let msg = serde_json::from_str::<ApiError>(&text)
                .map(|e| e.error)
                .unwrap_or(text);
            anyhow::bail!("agent error ({}): {}", status, self.guard.redact(&msg));
        }
        serde_json::from_str(&text)
            .with_context(|| format!("failed to parse JSON response: {}", self.guard.redact(&text)))
    }

    async fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let resp = self
            .http
            .get(self.url(path))
            .send()
            .await
            .map_err(|e| anyhow::anyhow!("bridge request failed: {}", self.guard.redact(&e.to_string())))?;
        self.decode_resp(resp).await
    }

    async fn post_json<B: Serialize, T: DeserializeOwned>(&self, path: &str, body: &B) -> Result<T> {
        let resp = self
            .http
            .post(self.url(path))
            .json(body)
            .send()
            .await
            .map_err(|e| anyhow::anyhow!("bridge request failed: {}", self.guard.redact(&e.to_string())))?;
        self.decode_resp(resp).await
    }

    pub async fn health(&self) -> Result<HealthResponse> {
        self.get_json("/v1/health").await
    }

    pub async fn fs_read(&self, req: &FsReadRequest) -> Result<FsReadResponse> {
        self.post_json("/v1/fs/read", req).await
    }

    pub async fn fs_write(&self, req: &FsWriteRequest) -> Result<FsWriteResponse> {
        self.post_json("/v1/fs/write", req).await
    }

    pub async fn fs_edit(&self, req: &FsEditRequest) -> Result<FsEditResponse> {
        self.post_json("/v1/fs/edit", req).await
    }

    pub async fn fs_list(&self, req: &FsListRequest) -> Result<FsListResponse> {
        self.post_json("/v1/fs/list", req).await
    }

    pub async fn fs_search(&self, req: &FsSearchRequest) -> Result<FsSearchResponse> {
        self.post_json("/v1/fs/search", req).await
    }

    pub async fn fs_push(&self, local_path: &Path, remote_path: &str) -> Result<FsBinaryTransferResponse> {
        let raw = tokio::fs::read(local_path)
            .await
            .with_context(|| format!("failed to read local file {}", local_path.display()))?;
        let compressed = tokio::task::spawn_blocking(move || zstd::encode_all(&raw[..], 3)).await??;
        let resp = self
            .http
            .post(self.url("/v1/fs/upload"))
            .query(&[("path", remote_path)])
            .body(compressed)
            .send()
            .await
            .map_err(|e| anyhow::anyhow!("fs_push failed: {}", self.guard.redact(&e.to_string())))?;
        self.decode_resp(resp).await
    }

    pub async fn fs_pull(&self, remote_path: &str, local_path: &Path) -> Result<FsBinaryTransferResponse> {
        let resp = self
            .http
            .get(self.url("/v1/fs/download"))
            .query(&[("path", remote_path)])
            .send()
            .await
            .map_err(|e| anyhow::anyhow!("fs_pull failed: {}", self.guard.redact(&e.to_string())))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await?;
            anyhow::bail!("fs_pull error ({}): {}", status, self.guard.redact(&text));
        }
        let expected_sha = resp
            .headers()
            .get("x-file-sha256")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        let compressed = resp.bytes().await?.to_vec();
        let raw = tokio::task::spawn_blocking(move || zstd::decode_all(&compressed[..])).await??;
        let mut hasher = Sha256::new();
        hasher.update(&raw);
        let actual_sha = hex::encode(hasher.finalize());
        if let Some(exp) = expected_sha {
            if exp != actual_sha {
                anyhow::bail!("checksum mismatch on downloaded file");
            }
        }
        if let Some(parent) = local_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let bytes = raw.len();
        tokio::fs::write(local_path, &raw).await?;
        Ok(FsBinaryTransferResponse {
            ok: true,
            path: local_path.to_string_lossy().into_owned(),
            bytes,
            sha256: actual_sha,
        })
    }

    pub async fn exec(&self, req: &ExecRequest) -> Result<ExecResponse> {
        self.post_json("/v1/exec", req).await
    }

    pub async fn job_start(&self, req: &JobStartRequest) -> Result<JobInfo> {
        self.post_json("/v1/jobs", req).await
    }

    pub async fn job_list(&self) -> Result<Vec<JobInfo>> {
        self.get_json("/v1/jobs").await
    }

    pub async fn job_logs(&self, id: &str, tail: usize) -> Result<JobLogsResponse> {
        self.get_json(&format!("/v1/jobs/{}/logs?tail={}", id, tail))
            .await
    }

    pub async fn job_kill(&self, id: &str) -> Result<JobInfo> {
        self.post_json(&format!("/v1/jobs/{}/kill", id), &serde_json::json!({}))
            .await
    }

    pub async fn gpu(&self) -> Result<GpuResponse> {
        self.get_json("/v1/gpu").await
    }

    pub async fn emu_list(&self) -> Result<EmuListResponse> {
        self.get_json("/v1/emu/list").await
    }

    pub async fn emu_start(&self, req: &EmuActionRequest) -> Result<EmuActionResponse> {
        self.post_json("/v1/emu/start", req).await
    }

    pub async fn emu_stop(&self, req: &EmuActionRequest) -> Result<EmuActionResponse> {
        self.post_json("/v1/emu/stop", req).await
    }

    pub async fn emu_adb(&self, req: &EmuAdbRequest) -> Result<ExecResponse> {
        self.post_json("/v1/emu/adb", req).await
    }

    pub async fn emu_install_apk(
        &self,
        apk_path: &Path,
        serial: Option<&str>,
    ) -> Result<EmuInstallResponse> {
        let raw = tokio::fs::read(apk_path)
            .await
            .with_context(|| format!("failed to read APK {}", apk_path.display()))?;
        let mut hasher = Sha256::new();
        hasher.update(&raw);
        let sha_hex = hex::encode(hasher.finalize());

        let mut url = self.url("/v1/emu/install");
        if let Some(s) = serial {
            url.push_str(&format!("?serial={}", s));
        }

        // Fast path: check SHA256 cache on Windows before uploading
        let probe = self
            .http
            .post(&url)
            .header("x-apk-sha256", &sha_hex)
            .body(Vec::<u8>::new())
            .send()
            .await?;
        if probe.status().is_success() {
            return self.decode_resp(probe).await;
        }

        // Compress with zstd (level 3: fast + strong compression for APKs)
        let compressed = tokio::task::spawn_blocking(move || zstd::encode_all(&raw[..], 3)).await??;
        let resp = self
            .http
            .post(&url)
            .header("x-apk-sha256", &sha_hex)
            .body(compressed)
            .send()
            .await?;
        self.decode_resp(resp).await
    }

    pub async fn emu_screenshot(&self, serial: Option<&str>, save_to: &Path) -> Result<usize> {
        let mut url = self.url("/v1/emu/screenshot");
        if let Some(s) = serial {
            url.push_str(&format!("?serial={}", s));
        }
        let resp = self.http.get(&url).send().await?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await?;
            anyhow::bail!("screenshot error ({}): {}", status, self.guard.redact(&text));
        }
        let bytes = resp.bytes().await?;
        if let Some(parent) = save_to.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::write(save_to, &bytes).await?;
        Ok(bytes.len())
    }

    pub async fn disk_audit(&self, req: &DiskAuditRequest) -> Result<DiskAuditResponse> {
        self.post_json("/v1/disk/audit", req).await
    }

    pub async fn lock_list(&self) -> Result<Vec<LockInfo>> {
        self.get_json("/v1/locks").await
    }

    pub async fn lock_acquire(&self, req: &LockAcquireRequest) -> Result<LockInfo> {
        self.post_json("/v1/locks", req).await
    }

    pub async fn lock_release(&self, req: &LockReleaseRequest) -> Result<serde_json::Value> {
        self.post_json("/v1/locks/release", req).await
    }

    /// Starts a local loopback TCP forwarder on Mac (`127.0.0.1:local_port`)
    /// bridged over WebSocket to Windows `127.0.0.1:remote_port`.
    pub async fn serve_tcp_forward(&self, local_port: u16, remote_port: u16) -> Result<()> {
        let listener = TcpListener::bind(("127.0.0.1", local_port))
            .await
            .with_context(|| format!("failed to bind 127.0.0.1:{}", local_port))?;
        let ws_base = self
            .active_endpoint
            .trim_end_matches('/')
            .replacen("http://", "ws://", 1)
            .replacen("https://", "wss://", 1);
        let ws_url = format!("{}/v1/tcp?port={}", ws_base, remote_port);
        let auth = format!("Bearer {}", self.cfg.auth_token);

        eprintln!(
            "[winbridge] forwarding 127.0.0.1:{} -> <{}>:127.0.0.1:{} (Ctrl+C to stop)",
            local_port, self.cfg.target_alias, remote_port
        );

        loop {
            let (socket, _) = listener.accept().await?;
            let _ = socket.set_nodelay(true);
            let url_clone = ws_url.clone();
            let auth_clone = auth.clone();
            tokio::spawn(async move {
                let Ok(mut req) = url_clone.into_client_request() else {
                    return;
                };
                if let Ok(hv) = HeaderValue::from_str(&auth_clone) {
                    req.headers_mut().insert(AUTHORIZATION, hv);
                }
                let Ok((ws_stream, _)) = tokio_tungstenite::connect_async(req).await else {
                    return;
                };
                let (mut ws_tx, mut ws_rx) = ws_stream.split();
                let (mut tcp_r, mut tcp_w) = socket.into_split();

                let c1 = tokio::spawn(async move {
                    let mut buf = vec![0u8; 32 * 1024];
                    loop {
                        match tcp_r.read(&mut buf).await {
                            Ok(0) => break,
                            Ok(n) => {
                                if ws_tx
                                    .send(Message::Binary(buf[..n].to_vec().into()))
                                    .await
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            Err(_) => break,
                        }
                    }
                    let _ = ws_tx.close().await;
                });

                let c2 = tokio::spawn(async move {
                    while let Some(Ok(msg)) = ws_rx.next().await {
                        match msg {
                            Message::Binary(data) => {
                                if tcp_w.write_all(&data).await.is_err() {
                                    break;
                                }
                            }
                            Message::Close(_) => break,
                            _ => {}
                        }
                    }
                    let _ = tcp_w.shutdown().await;
                });

                tokio::select! {
                    _ = c1 => {},
                    _ = c2 => {},
                }
            });
        }
    }

    /// Idempotent, non-blocking background ADB/TCP forwarder for CLI `--bg` and MCP `win_emu_attach`.
    pub async fn ensure_emu_attach_bg(&self, local_port: u16, remote_port: u16) -> Result<serde_json::Value> {
        let addr = format!("127.0.0.1:{}", local_port);
        let already_listening = tokio::time::timeout(
            Duration::from_millis(250),
            tokio::net::TcpStream::connect(&addr),
        )
        .await
        .map(|r| r.is_ok())
        .unwrap_or(false);

        if !already_listening {
            let exe = std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("winbridge"));
            let _child = std::process::Command::new(exe)
                .args([
                    "port",
                    "forward",
                    &local_port.to_string(),
                    &remote_port.to_string(),
                ])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .context("failed to spawn background winbridge port forwarder")?;

            // Wait up to 2s for local loopback listener to bind
            for _ in 0..20 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                if tokio::net::TcpStream::connect(&addr).await.is_ok() {
                    break;
                }
            }
        }

        let out = tokio::process::Command::new("adb")
            .args(["connect", &addr])
            .output()
            .await
            .ok();
        let adb_msg = out
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();

        Ok(serde_json::json!({
            "ok": true,
            "reused": already_listening,
            "serial": addr,
            "local_port": local_port,
            "remote_port": remote_port,
            "adb_connect": adb_msg
        }))
    }
}

async fn select_fastest_endpoint(
    http: &reqwest::Client,
    candidates: &[String],
    fallback: &str,
) -> String {
    let mut set = tokio::task::JoinSet::new();
    for ep in candidates {
        let client = http.clone();
        let ep_str = ep.clone();
        let url = format!("{}/v1/health", ep_str.trim_end_matches('/'));
        set.spawn(async move {
            let ok = tokio::time::timeout(Duration::from_millis(1500), client.get(&url).send())
                .await
                .ok()
                .and_then(|r| r.ok())
                .map(|resp| resp.status().is_success())
                .unwrap_or(false);
            (ok, ep_str)
        });
    }
    while let Some(res) = set.join_next().await {
        if let Ok((true, ep)) = res {
            set.abort_all();
            return ep;
        }
    }
    fallback.to_string()
}
