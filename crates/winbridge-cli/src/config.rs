use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use winbridge_core::{PrivacyConfig, PrivacyGuard};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientConfig {
    #[serde(default = "default_endpoint")]
    pub endpoint: String,
    /// Optional ordered/multi-path endpoints for lowest-latency auto-selection & failover
    /// (e.g. ["http://192.168.x.x:17777", "http://127.0.0.1:17778", "http://127.0.0.1:17777"])
    #[serde(default)]
    pub endpoints: Vec<String>,
    pub auth_token: String,
    #[serde(default = "default_target_alias")]
    pub target_alias: String,
    #[serde(default = "default_adb_local_port")]
    pub default_adb_local_port: u16,
    #[serde(default)]
    pub modules_dir: Option<String>,
    #[serde(default)]
    pub privacy: PrivacyConfig,
}

fn default_endpoint() -> String {
    "http://127.0.0.1:17777".to_string()
}

fn default_target_alias() -> String {
    "win-gpu".to_string()
}

fn default_adb_local_port() -> u16 {
    15555
}

impl ClientConfig {
    pub fn default_dir() -> PathBuf {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join(".config").join("winbridge");
        }
        PathBuf::from(".winbridge")
    }

    pub fn default_config_path() -> PathBuf {
        if let Ok(p) = std::env::var("WINBRIDGE_CONFIG") {
            return PathBuf::from(p);
        }
        Self::default_dir().join("config.toml")
    }

    pub fn modules_path(&self) -> PathBuf {
        if let Some(ref d) = self.modules_dir {
            return PathBuf::from(d);
        }
        Self::default_dir().join("modules")
    }

    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path).with_context(|| {
            format!(
                "failed to read winbridge config at {}. Run setup or create config.toml.",
                path.display()
            )
        })?;
        let cfg: Self = toml::from_str(&raw).context("failed to parse winbridge config.toml")?;
        Ok(cfg)
    }

    pub fn privacy_guard(&self) -> PrivacyGuard {
        PrivacyGuard::new(self.privacy.clone())
    }
}
