use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentConfig {
    #[serde(default = "default_bind")]
    pub bind_addr: String,
    /// Optional RFC1918 private LAN bind address (e.g. "192.168.x.x:17777") for ~2ms direct LAN access
    /// when Mac is on the same home/router LAN. Strictly refuses public IPs or 0.0.0.0.
    #[serde(default)]
    pub lan_bind_addr: Option<String>,
    pub auth_token: String,
    #[serde(default = "default_node_alias")]
    pub node_alias: String,
    #[serde(default = "default_allowed_roots")]
    pub allowed_roots: Vec<String>,
    #[serde(default = "default_denied_substrings")]
    pub denied_path_substrings: Vec<String>,
    #[serde(default = "default_wsl_distro")]
    pub wsl_default_distro: String,
    pub mumu_manager_path: Option<String>,
    pub android_sdk_path: Option<String>,
    pub android_user_home: Option<String>,
    #[serde(default = "default_apk_cache_dir")]
    pub apk_cache_dir: String,
    /// Allowed loopback target ports/ranges for `/v1/tcp` forwarding (e.g. "5037", "5554-5585", "3000-9999").
    #[serde(default = "default_allowed_tunnel_ports")]
    pub allowed_tunnel_ports: Vec<String>,
    /// Explicitly denied sensitive loopback ports (always take precedence over allowed_tunnel_ports).
    #[serde(default = "default_denied_tunnel_ports")]
    pub denied_tunnel_ports: Vec<u16>,
}

fn default_bind() -> String {
    "127.0.0.1:17777".to_string()
}

fn default_node_alias() -> String {
    "win-gpu".to_string()
}

fn default_allowed_roots() -> Vec<String> {
    vec![r"D:\".to_string(), r"F:\".to_string()]
}

fn default_denied_substrings() -> Vec<String> {
    vec![
        "flclash".to_string(),
        ".ssh".to_string(),
        "tailscale".to_string(),
        "credential".to_string(),
        "appdata\\roaming\\microsoft\\protect".to_string(),
        "windows\\system32\\config".to_string(),
        "winbridge\\agent.toml".to_string(),
    ]
}

fn default_wsl_distro() -> String {
    "Ubuntu-22.04".to_string()
}

fn default_apk_cache_dir() -> String {
    r"F:\dev\.winbridge-cache\apks".to_string()
}

fn default_allowed_tunnel_ports() -> Vec<String> {
    vec![
        "5037".to_string(),
        "5554-5585".to_string(),
        "16384-16500".to_string(),
        "3000-9999".to_string(),
    ]
}

fn default_denied_tunnel_ports() -> Vec<u16> {
    vec![22, 135, 139, 445, 3389, 5985, 5986, 7890, 9090, 17777]
}

fn strip_win_verbatim(p: &Path) -> String {
    let s = p.to_string_lossy().to_string();
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        s
    }
}

impl AgentConfig {
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read agent config at {}", path.display()))?;
        let cfg: Self = toml::from_str(&raw).context("failed to parse agent.toml")?;
        if cfg.auth_token.trim().len() < 16 {
            anyhow::bail!("auth_token in agent.toml must be at least 16 characters");
        }
        Ok(cfg)
    }

    pub fn default_config_path() -> PathBuf {
        if let Ok(p) = std::env::var("WINBRIDGE_AGENT_CONFIG") {
            return PathBuf::from(p);
        }
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join("winbridge").join("agent.toml");
        }
        PathBuf::from("agent.toml")
    }

    fn check_raw_path_rules(&self, normalized: &str) -> Result<()> {
        let lower = normalized.to_ascii_lowercase();
        for denied in &self.denied_path_substrings {
            if lower.contains(&denied.to_ascii_lowercase()) {
                anyhow::bail!("path access denied by sensitive path policy");
            }
        }
        let allowed = self.allowed_roots.iter().any(|root| {
            let r = root.replace('/', "\\").to_ascii_lowercase();
            lower.starts_with(&r)
        });
        if !allowed {
            anyhow::bail!(
                "path is outside allowed roots ({}). Configure allowed_roots in agent.toml to expand.",
                self.allowed_roots.join(", ")
            );
        }
        Ok(())
    }

    /// Validates a Windows path against allowed roots, denylist, traversal, and Junction/symlink escapes.
    pub fn is_windows_path_allowed(&self, raw_path: &str) -> Result<PathBuf> {
        let normalized = raw_path.replace('/', "\\");
        if normalized.contains("..\\") || normalized.ends_with("..") {
            anyhow::bail!("path traversal `..` is not allowed; pass a clean absolute path");
        }
        self.check_raw_path_rules(&normalized)?;

        let pb = PathBuf::from(&normalized);
        // Canonicalize target or nearest existing ancestor to block NTFS Junction / symlink escapes
        let mut probe = pb.as_path();
        loop {
            if probe.exists() {
                if let Ok(canon) = std::fs::canonicalize(probe) {
                    let canon_str = strip_win_verbatim(&canon).replace('/', "\\");
                    self.check_raw_path_rules(&canon_str).map_err(|_| {
                        anyhow::anyhow!("path resolves via symlink/junction outside allowed roots")
                    })?;
                }
                break;
            }
            match probe.parent() {
                Some(parent) if parent != probe => probe = parent,
                _ => break,
            }
        }
        Ok(pb)
    }

    pub fn is_wsl_path_allowed(&self, wsl_path: &str) -> Result<String> {
        let clean = wsl_path.trim();
        if clean.is_empty() || !clean.starts_with('/') {
            anyhow::bail!("WSL path must be an absolute Linux path starting with `/`");
        }
        if clean.contains("..") {
            anyhow::bail!("path traversal `..` is not allowed");
        }
        let lower = clean.to_ascii_lowercase();
        for blocked in ["/.ssh", "/etc/shadow", "/etc/passwd", "flclash", "tailscale"] {
            if lower.contains(blocked) {
                anyhow::bail!("WSL path denied by privacy policy");
            }
        }
        let ok = lower.starts_with("/home/")
            || lower.starts_with("/tmp/")
            || lower.starts_with("/mnt/d")
            || lower.starts_with("/mnt/f")
            || lower.starts_with("/workspace/");
        if !ok {
            anyhow::bail!(
                "WSL path must be under /home/, /tmp/, /workspace/, /mnt/d, or /mnt/f"
            );
        }
        Ok(clean.to_string())
    }

    /// Checks whether a Windows loopback port is permitted for `/v1/tcp` WebSocket tunneling.
    pub fn is_tunnel_port_allowed(&self, port: u16) -> Result<()> {
        if self.denied_tunnel_ports.contains(&port) {
            anyhow::bail!("tunnel target port {} is blocked by agent security policy", port);
        }
        for spec in &self.allowed_tunnel_ports {
            let s = spec.trim();
            if let Some((a, b)) = s.split_once('-') {
                if let (Ok(lo), Ok(hi)) = (a.trim().parse::<u16>(), b.trim().parse::<u16>()) {
                    if port >= lo && port <= hi {
                        return Ok(());
                    }
                }
            } else if let Ok(p) = s.parse::<u16>() {
                if port == p {
                    return Ok(());
                }
            }
        }
        anyhow::bail!(
            "tunnel target port {} is not in allowed_tunnel_ports ({})",
            port,
            self.allowed_tunnel_ports.join(", ")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_cfg() -> AgentConfig {
        AgentConfig {
            bind_addr: default_bind(),
            lan_bind_addr: None,
            auth_token: "0123456789abcdef0123456789abcdef".into(),
            node_alias: "win-gpu".into(),
            allowed_roots: default_allowed_roots(),
            denied_path_substrings: default_denied_substrings(),
            wsl_default_distro: default_wsl_distro(),
            mumu_manager_path: None,
            android_sdk_path: None,
            android_user_home: None,
            apk_cache_dir: default_apk_cache_dir(),
            allowed_tunnel_ports: default_allowed_tunnel_ports(),
            denied_tunnel_ports: default_denied_tunnel_ports(),
        }
    }

    #[test]
    fn tunnel_port_policy_blocks_sensitive_and_allows_adb_dev() {
        let cfg = test_cfg();
        assert!(cfg.is_tunnel_port_allowed(5555).is_ok());
        assert!(cfg.is_tunnel_port_allowed(5037).is_ok());
        assert!(cfg.is_tunnel_port_allowed(16384).is_ok());
        assert!(cfg.is_tunnel_port_allowed(8080).is_ok());
        assert!(cfg.is_tunnel_port_allowed(445).is_err());
        assert!(cfg.is_tunnel_port_allowed(135).is_err());
        assert!(cfg.is_tunnel_port_allowed(9090).is_err());
        assert!(cfg.is_tunnel_port_allowed(17777).is_err());
        assert!(cfg.is_tunnel_port_allowed(22).is_err());
    }

    #[test]
    fn path_policy_enforces_roots_and_denylist() {
        let cfg = test_cfg();
        assert!(cfg.is_windows_path_allowed(r"F:\dev\hello.txt").is_ok());
        assert!(cfg.is_windows_path_allowed(r"D:\work\test.rs").is_ok());
        assert!(cfg.is_windows_path_allowed(r"C:\Windows\System32\cmd.exe").is_err());
        assert!(cfg.is_windows_path_allowed(r"F:\dev\..\Windows").is_err());
        assert!(cfg.is_windows_path_allowed(r"F:\dev\.ssh\id_rsa").is_err());
    }
}
