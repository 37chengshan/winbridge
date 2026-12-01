#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod config;
mod disk_ops;
mod emu_ops;
mod exec_ops;
mod fs_ops;
mod gpu_ops;
mod lock_ops;
mod no_window;
mod tcp_tunnel;

use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path as AxumPath, Query, State, WebSocketUpgrade},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use config::AgentConfig;
use exec_ops::JobManager;
use lock_ops::LeaseManager;
use serde::Deserialize;
use std::sync::Arc;
use std::time::Instant;
use winbridge_core::{
    constant_time_eq, ApiError, DiskAuditRequest, EmuActionRequest, EmuAdbRequest, ExecRequest,
    FsEditRequest, FsListRequest, FsReadRequest, FsSearchRequest, FsWriteRequest, HealthResponse,
    JobStartRequest, LockAcquireRequest, LockReleaseRequest,
};

#[derive(Clone)]
struct AppState {
    cfg: Arc<AgentConfig>,
    jobs: JobManager,
    leases: LeaseManager,
    started_at: Instant,
}

fn caller_owner(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-winbridge-owner")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn verify_auth(headers: &HeaderMap, expected: &str) -> Result<(), (StatusCode, Json<ApiError>)> {
    let raw = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let token = raw.strip_prefix("Bearer ").unwrap_or("");
    if !constant_time_eq(token.as_bytes(), expected.as_bytes()) {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(ApiError {
                error: "unauthorized".to_string(),
            }),
        ));
    }
    Ok(())
}

fn err_resp(e: anyhow::Error) -> (StatusCode, Json<ApiError>) {
    (
        StatusCode::BAD_REQUEST,
        Json(ApiError {
            error: e.to_string(),
        }),
    )
}

async fn health(
    State(st): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<HealthResponse>, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    let (free_ram_gb, total_ram_gb) = exec_ops::query_ram_gb().await;
    Ok(Json(HealthResponse {
        status: "ok".to_string(),
        node_alias: st.cfg.node_alias.clone(),
        os: std::env::consts::OS.to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        allowed_roots: st.cfg.allowed_roots.clone(),
        wsl_default_distro: Some(st.cfg.wsl_default_distro.clone()),
        uptime_secs: st.started_at.elapsed().as_secs(),
        free_ram_gb,
        total_ram_gb,
        active_jobs: st.jobs.active_count(),
        active_locks: st.leases.list().len(),
    }))
}

async fn handle_fs_read(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<FsReadRequest>,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    fs_ops::fs_read(&st.cfg, req).await.map(Json).map_err(err_resp)
}

async fn handle_fs_write(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<FsWriteRequest>,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    let owner = caller_owner(&headers);
    let res_key = format!("path:{}", req.path.replace('/', "\\").to_ascii_lowercase());
    st.leases
        .check_access(&res_key, owner.as_deref())
        .map_err(err_resp)?;
    let mtx = st.leases.path_mutex(&req.path);
    let _guard = mtx.lock().await;
    fs_ops::fs_write(&st.cfg, req).await.map(Json).map_err(err_resp)
}

async fn handle_fs_edit(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<FsEditRequest>,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    let owner = caller_owner(&headers);
    let res_key = format!("path:{}", req.path.replace('/', "\\").to_ascii_lowercase());
    st.leases
        .check_access(&res_key, owner.as_deref())
        .map_err(err_resp)?;
    let mtx = st.leases.path_mutex(&req.path);
    let _guard = mtx.lock().await;
    fs_ops::fs_edit(&st.cfg, req).await.map(Json).map_err(err_resp)
}

async fn handle_fs_list(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<FsListRequest>,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    fs_ops::fs_list(&st.cfg, req).await.map(Json).map_err(err_resp)
}

async fn handle_fs_search(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<FsSearchRequest>,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    fs_ops::fs_search(&st.cfg, req).await.map(Json).map_err(err_resp)
}

async fn handle_exec(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ExecRequest>,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    exec_ops::exec_command(&st.cfg, req).await.map(Json).map_err(err_resp)
}

async fn handle_job_start(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(mut req): Json<JobStartRequest>,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    if req.owner.is_none() {
        req.owner = caller_owner(&headers);
    }
    st.jobs.start_job(&st.cfg, req).await.map(Json).map_err(err_resp)
}

async fn handle_job_list(
    State(st): State<AppState>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    Ok(Json(st.jobs.list_jobs()))
}

#[derive(Deserialize)]
struct TailQuery {
    tail: Option<usize>,
}

async fn handle_job_logs(
    State(st): State<AppState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<TailQuery>,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    st.jobs
        .get_logs(&id, q.tail.unwrap_or(200))
        .map(Json)
        .map_err(err_resp)
}

async fn handle_job_kill(
    State(st): State<AppState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    st.jobs.kill_job(&id).map(Json).map_err(err_resp)
}

async fn handle_gpu(
    State(st): State<AppState>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    gpu_ops::query_gpu().await.map(Json).map_err(err_resp)
}

async fn handle_emu_list(
    State(st): State<AppState>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    emu_ops::emu_list(&st.cfg).await.map(Json).map_err(err_resp)
}

async fn handle_emu_start(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<EmuActionRequest>,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    emu_ops::emu_start(&st.cfg, req).await.map(Json).map_err(err_resp)
}

async fn handle_emu_stop(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<EmuActionRequest>,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    emu_ops::emu_stop(&st.cfg, req).await.map(Json).map_err(err_resp)
}

async fn handle_emu_adb(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<EmuAdbRequest>,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    let owner = caller_owner(&headers);
    let serial_key = req.serial.as_deref().unwrap_or("default");
    st.leases
        .check_access(&format!("emu:{}", serial_key), owner.as_deref())
        .map_err(err_resp)?;
    let mtx = st.leases.emu_mutex(serial_key);
    let _guard = mtx.lock().await;
    emu_ops::emu_adb_exec(&st.cfg, req).await.map(Json).map_err(err_resp)
}

#[derive(Deserialize)]
struct SerialQuery {
    serial: Option<String>,
}

async fn handle_emu_install(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<SerialQuery>,
    body: Bytes,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    let owner = caller_owner(&headers);
    let serial_key = q.serial.as_deref().unwrap_or("default");
    st.leases
        .check_access(&format!("emu:{}", serial_key), owner.as_deref())
        .map_err(err_resp)?;
    let mtx = st.leases.emu_mutex(serial_key);
    let _guard = mtx.lock().await;
    let sha = headers
        .get("x-apk-sha256")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    emu_ops::emu_install_zstd_apk(&st.cfg, body.to_vec(), sha, q.serial)
        .await
        .map(Json)
        .map_err(err_resp)
}

async fn handle_lock_list(
    State(st): State<AppState>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    Ok(Json(st.leases.list()))
}

async fn handle_lock_acquire(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<LockAcquireRequest>,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    st.leases.acquire(req).map(Json).map_err(|e| {
        let code = if e.to_string().starts_with("CONFLICT:") {
            StatusCode::CONFLICT
        } else {
            StatusCode::BAD_REQUEST
        };
        (code, Json(ApiError { error: e.to_string() }))
    })
}

async fn handle_lock_release(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<LockReleaseRequest>,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    st.leases
        .release(req)
        .map(|released| Json(serde_json::json!({ "released": released })))
        .map_err(err_resp)
}

async fn handle_emu_screenshot(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<SerialQuery>,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    let png = emu_ops::emu_screenshot_png(&st.cfg, q.serial)
        .await
        .map_err(err_resp)?;
    Ok(([("content-type", "image/png")], png))
}

async fn handle_disk_audit(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<DiskAuditRequest>,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    disk_ops::run_disk_audit(req).await.map(Json).map_err(err_resp)
}

#[derive(Deserialize)]
struct PathQuery {
    path: String,
}

async fn handle_fs_upload(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<PathQuery>,
    body: Bytes,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    let owner = caller_owner(&headers);
    let res_key = format!("path:{}", q.path.replace('/', "\\").to_ascii_lowercase());
    st.leases
        .check_access(&res_key, owner.as_deref())
        .map_err(err_resp)?;
    let mtx = st.leases.path_mutex(&q.path);
    let _guard = mtx.lock().await;
    fs_ops::fs_upload_zstd(&st.cfg, &q.path, body.to_vec())
        .await
        .map(Json)
        .map_err(err_resp)
}

async fn handle_fs_download(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<PathQuery>,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    let (compressed, sha256, raw_len) = fs_ops::fs_download_zstd(&st.cfg, &q.path)
        .await
        .map_err(err_resp)?;
    Ok((
        [
            ("content-type", "application/zstd".to_string()),
            ("x-file-sha256", sha256),
            ("x-file-bytes", raw_len.to_string()),
        ],
        compressed,
    ))
}

#[derive(Deserialize)]
struct TcpTunnelQuery {
    port: u16,
}

async fn handle_tcp_ws(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TcpTunnelQuery>,
    ws: WebSocketUpgrade,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    verify_auth(&headers, &st.cfg.auth_token)?;
    if let Err(e) = st.cfg.is_tunnel_port_allowed(q.port) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(ApiError {
                error: e.to_string(),
            }),
        ));
    }
    Ok(ws.on_upgrade(move |socket| tcp_tunnel::handle_tcp_tunnel(socket, q.port)))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let cfg_path = std::env::args()
        .nth(1)
        .map(std::path::PathBuf::from)
        .unwrap_or_else(AgentConfig::default_config_path);
    let cfg = AgentConfig::load(&cfg_path)?;

    // Safety guard: enforce loopback-only binding so Windows never exposes a LAN/WAN port
    if !cfg.bind_addr.starts_with("127.0.0.1:") && !cfg.bind_addr.starts_with("[::1]:") {
        anyhow::bail!(
            "Refusing non-loopback bind_addr `{}`. winbridge-agent must bind 127.0.0.1 only.",
            cfg.bind_addr
        );
    }

    let bind = cfg.bind_addr.clone();
    let lan_bind = cfg.lan_bind_addr.clone();
    let state = AppState {
        cfg: Arc::new(cfg),
        jobs: JobManager::default(),
        leases: LeaseManager::default(),
        started_at: Instant::now(),
    };

    let app = Router::new()
        .route("/v1/health", get(health))
        .route("/v1/fs/read", post(handle_fs_read))
        .route("/v1/fs/write", post(handle_fs_write))
        .route("/v1/fs/edit", post(handle_fs_edit))
        .route("/v1/fs/list", post(handle_fs_list))
        .route("/v1/fs/search", post(handle_fs_search))
        .route("/v1/fs/upload", post(handle_fs_upload))
        .route("/v1/fs/download", get(handle_fs_download))
        .route("/v1/exec", post(handle_exec))
        .route("/v1/jobs", get(handle_job_list).post(handle_job_start))
        .route("/v1/jobs/{id}/logs", get(handle_job_logs))
        .route("/v1/jobs/{id}/kill", post(handle_job_kill))
        .route("/v1/gpu", get(handle_gpu))
        .route("/v1/emu/list", get(handle_emu_list))
        .route("/v1/emu/start", post(handle_emu_start))
        .route("/v1/emu/stop", post(handle_emu_stop))
        .route("/v1/emu/adb", post(handle_emu_adb))
        .route("/v1/emu/install", post(handle_emu_install))
        .route("/v1/emu/screenshot", get(handle_emu_screenshot))
        .route("/v1/disk/audit", post(handle_disk_audit))
        .route("/v1/locks", get(handle_lock_list).post(handle_lock_acquire))
        .route("/v1/locks/release", post(handle_lock_release))
        .route("/v1/tcp", get(handle_tcp_ws))
        .layer(DefaultBodyLimit::max(256 * 1024 * 1024))
        .with_state(state);

    // Optional RFC1918 private LAN listener (never fatal if LAN IP is unavailable; strictly refuses 0.0.0.0/public IPs)
    if let Some(ref lb) = lan_bind {
        if is_rfc1918_socket_addr(lb) {
            if let Ok(lan_listener) = tokio::net::TcpListener::bind(lb).await {
                let lan_app = app.clone();
                let lb_log = lb.clone();
                tokio::spawn(async move {
                    tracing::info!("winbridge-agent also listening on private LAN {}", lb_log);
                    let _ = axum::serve(lan_listener, lan_app).await;
                });
            } else {
                tracing::warn!("failed to bind optional lan_bind_addr (loopback still active)");
            }
        } else {
            tracing::warn!("refusing non-RFC1918 lan_bind_addr (only 192.168.x.x / 10.x.x.x / 172.16-31.x.x allowed)");
        }
    }

    let listener = tokio::net::TcpListener::bind(&bind).await?;
    tracing::info!("winbridge-agent listening on loopback {}", bind);
    axum::serve(listener, app).await?;
    Ok(())
}

fn is_rfc1918_socket_addr(addr: &str) -> bool {
    let Ok(sa) = addr.parse::<std::net::SocketAddr>() else {
        return false;
    };
    match sa.ip() {
        std::net::IpAddr::V4(v4) => {
            let [a, b, _, _] = v4.octets();
            a == 10 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168)
        }
        std::net::IpAddr::V6(_) => false,
    }
}
