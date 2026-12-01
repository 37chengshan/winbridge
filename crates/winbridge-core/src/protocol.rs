use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthResponse {
    pub status: String,
    pub node_alias: String,
    pub os: String,
    pub version: String,
    pub allowed_roots: Vec<String>,
    pub wsl_default_distro: Option<String>,
    pub uptime_secs: u64,
    #[serde(default)]
    pub free_ram_gb: Option<f64>,
    #[serde(default)]
    pub total_ram_gb: Option<f64>,
    #[serde(default)]
    pub active_jobs: usize,
    #[serde(default)]
    pub active_locks: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsReadRequest {
    pub path: String,
    pub start_line: Option<usize>,
    pub end_line: Option<usize>,
    #[serde(default)]
    pub wsl: bool,
    pub wsl_distro: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsReadResponse {
    pub path: String,
    pub total_lines: usize,
    pub start_line: usize,
    pub end_line: usize,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsWriteRequest {
    pub path: String,
    pub content: String,
    #[serde(default)]
    pub append: bool,
    #[serde(default)]
    pub wsl: bool,
    pub wsl_distro: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsWriteResponse {
    pub path: String,
    pub bytes_written: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsEditRequest {
    pub path: String,
    pub target: String,
    pub replacement: String,
    #[serde(default)]
    pub replace_all: bool,
    #[serde(default)]
    pub wsl: bool,
    pub wsl_distro: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsEditResponse {
    pub path: String,
    pub replacements: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsListRequest {
    pub path: String,
    pub max_depth: Option<usize>,
    #[serde(default)]
    pub wsl: bool,
    pub wsl_distro: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsListResponse {
    pub path: String,
    pub entries: Vec<FsEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsSearchRequest {
    pub path: String,
    pub pattern: String,
    pub glob: Option<String>,
    #[serde(default)]
    pub case_sensitive: bool,
    pub max_results: Option<usize>,
    #[serde(default)]
    pub wsl: bool,
    pub wsl_distro: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsBinaryTransferResponse {
    pub ok: bool,
    pub path: String,
    pub bytes: usize,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsSearchMatch {
    pub path: String,
    pub line: usize,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsSearchResponse {
    pub matches: Vec<FsSearchMatch>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RuntimeKind {
    #[default]
    Pwsh,
    Cmd,
    Wsl,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecRequest {
    pub command: String,
    pub cwd: Option<String>,
    #[serde(default)]
    pub runtime: RuntimeKind,
    pub wsl_distro: Option<String>,
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecResponse {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
    pub timed_out: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobStartRequest {
    pub command: String,
    pub cwd: Option<String>,
    #[serde(default)]
    pub runtime: RuntimeKind,
    pub wsl_distro: Option<String>,
    pub name: Option<String>,
    pub owner: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub owner: String,
    pub runtime: RuntimeKind,
    pub status: String,
    pub exit_code: Option<i32>,
    pub started_at: String,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobLogsResponse {
    pub job: JobInfo,
    pub logs: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpuInfo {
    pub name: String,
    pub memory_used_mib: u64,
    pub memory_total_mib: u64,
    pub utilization_pct: u64,
    pub temperature_c: u64,
    pub driver_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpuResponse {
    pub gpus: Vec<GpuInfo>,
    pub processes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EmulatorKind {
    Mumu,
    Avd,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmulatorInstance {
    pub kind: EmulatorKind,
    pub name: String,
    pub index: Option<u32>,
    pub running: bool,
    pub adb_port: Option<u16>,
    pub adb_serial: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmuListResponse {
    pub instances: Vec<EmulatorInstance>,
    pub adb_devices: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmuActionRequest {
    pub kind: EmulatorKind,
    pub name: Option<String>,
    pub index: Option<u32>,
    #[serde(default)]
    pub headless: bool,
    #[serde(default = "default_wait_boot")]
    pub wait_boot: bool,
}

fn default_wait_boot() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmuActionResponse {
    pub ok: bool,
    pub message: String,
    pub adb_port: Option<u16>,
    pub adb_serial: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmuInstallResponse {
    pub ok: bool,
    pub cached: bool,
    pub sha256: String,
    pub adb_serial: String,
    pub output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmuAdbRequest {
    pub serial: Option<String>,
    pub args: Vec<String>,
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskAuditRequest {
    #[serde(default)]
    pub drives: Vec<String>,
    #[serde(default = "default_min_mb")]
    pub min_large_file_mb: u64,
}

fn default_min_mb() -> u64 {
    500
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskItem {
    pub path: String,
    pub size_bytes: u64,
    pub category: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriveSummary {
    pub drive: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub top_dirs: Vec<DiskItem>,
    pub large_files: Vec<DiskItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskAuditResponse {
    pub drives: Vec<DriveSummary>,
    pub known_caches: Vec<DiskItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LockAcquireRequest {
    /// Resource key, e.g. "emu:127.0.0.1:16384", "emu:mumu-0", "gpu:0", "path:f:\\dev\\proj"
    pub resource: String,
    /// Caller identity, e.g. "antigravity", "claude", "codex", "omp"
    pub owner: String,
    pub ttl_secs: Option<u64>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LockReleaseRequest {
    pub resource: String,
    pub owner: String,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LockInfo {
    pub resource: String,
    pub owner: String,
    pub reason: String,
    pub acquired_at: String,
    pub expires_at: String,
    pub ttl_remaining_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiError {
    pub error: String,
}
