use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PrivacyConfig {
    /// Exact strings to redact (e.g. Windows hostname, real username, relay IP, LAN IP, Tailscale IP)
    #[serde(default)]
    pub exact_redactions: Vec<ExactRule>,
    /// Whether to redact non-loopback IPv4/IPv6 addresses automatically
    #[serde(default = "default_true")]
    pub redact_ips: bool,
    /// Whether to redact MAC addresses
    #[serde(default = "default_true")]
    pub redact_macs: bool,
    /// Whether to redact common secret/token/subscription URL patterns
    #[serde(default = "default_true")]
    pub redact_secrets: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExactRule {
    pub pattern: String,
    pub replacement: String,
    #[serde(default = "default_true")]
    pub case_insensitive: bool,
    /// When true (or auto-detected for pure alphanumeric tokens like hostnames), enforces word boundaries
    /// so substrings inside unrelated words (e.g. `WorkingSet64`) are NOT corrupted.
    #[serde(default)]
    pub word_boundary: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct PrivacyGuard {
    config: PrivacyConfig,
    exact_compiled: Vec<(Regex, String)>,
}

fn ipv4_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"\b(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\b",
        )
        .unwrap()
    })
}

fn ipv6_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\b(?:[0-9a-f]{1,4}:){2,7}[0-9a-f]{0,4}\b").unwrap())
}

fn mac_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\b(?:[0-9a-f]{2}[:-]){5}[0-9a-f]{2}\b").unwrap())
}

fn secret_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(Bearer\s+[A-Za-z0-9._\-+/=]{12,}|(sk|ghp|gho|xoxb|AIza)[A-Za-z0-9_\-]{12,}|-----BEGIN [A-Z ]+PRIVATE KEY-----[\s\S]*?-----END [A-Z ]+PRIVATE KEY-----|https?://[^\s/]+/sub/[A-Za-z0-9_\-]+)")
            .unwrap()
    })
}

/// Returns true when a 4-part dotted number is clearly a software/kernel/package version
/// rather than a network IP address (e.g. `version 36.1.2.3`, `6.6.87.2-microsoft`, `cu12-9.5.1.17-py3`).
fn looks_like_version_context(full: &str, start: usize, end: usize) -> bool {
    let prefix = &full[..start];
    let suffix = &full[end..];
    let pref_lower = prefix
        .chars()
        .rev()
        .take(24)
        .collect::<String>()
        .chars()
        .rev()
        .collect::<String>()
        .to_ascii_lowercase();
    let suff_lower: String = suffix.chars().take(24).collect::<String>().to_ascii_lowercase();

    // Explicit version prefixes
    if pref_lower.ends_with("version ")
        || pref_lower.ends_with("ver ")
        || pref_lower.ends_with("ver=")
        || pref_lower.ends_with("version=")
        || pref_lower.ends_with("v")
        || pref_lower.ends_with("cu12-")
        || pref_lower.ends_with("cu11-")
        || pref_lower.ends_with("cu128-")
        || pref_lower.ends_with("build ")
    {
        // Make sure `v` isn't part of a word like `ipv` or `dev` or `srv`
        if pref_lower.ends_with('v') {
            let before_v = pref_lower.strip_suffix('v').unwrap_or("");
            if before_v
                .chars()
                .last()
                .map(|c| c.is_ascii_alphanumeric())
                .unwrap_or(false)
            {
                return false;
            }
        }
        return true;
    }

    // Explicit kernel / wheel / build suffixes
    if suff_lower.starts_with("-microsoft")
        || suff_lower.starts_with("-generic")
        || suff_lower.starts_with("-py3")
        || suff_lower.starts_with("-cp3")
        || suff_lower.starts_with("-win")
        || suff_lower.starts_with("-linux")
        || suff_lower.starts_with(".whl")
        || suff_lower.starts_with(".nupkg")
        || suff_lower.starts_with(".msi")
    {
        return true;
    }

    false
}

impl PrivacyGuard {
    pub fn new(config: PrivacyConfig) -> Self {
        let mut exact_compiled = Vec::new();
        for rule in &config.exact_redactions {
            let trimmed = rule.pattern.trim();
            if trimmed.is_empty() {
                continue;
            }
            let escaped = regex::escape(trimmed);
            // Auto-enable word boundary for pure alphanumeric/underscore identifiers (like hostnames/usernames)
            // so e.g. `king` does not corrupt `WorkingSet64`, while paths like `C:\Users\foo` still match!
            let is_alnum_word = trimmed
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_');
            let use_wb = rule.word_boundary.unwrap_or(is_alnum_word);
            let core = if use_wb {
                format!(r"\b{}\b", escaped)
            } else {
                escaped
            };
            let pat = if rule.case_insensitive {
                format!("(?i){}", core)
            } else {
                core
            };
            if let Ok(re) = Regex::new(&pat) {
                exact_compiled.push((re, rule.replacement.clone()));
            }
        }
        Self {
            config,
            exact_compiled,
        }
    }

    pub fn redact(&self, input: &str) -> String {
        let mut out = input.to_string();

        // 1. Exact configured replacements first (hostname, username, known IPs, paths)
        for (re, repl) in &self.exact_compiled {
            out = re.replace_all(&out, repl.as_str()).into_owned();
        }

        // 2. Secrets / tokens / private keys / subscription URLs
        if self.config.redact_secrets {
            out = secret_regex()
                .replace_all(&out, "[REDACTED_SECRET]")
                .into_owned();
        }

        // 3. MAC addresses
        if self.config.redact_macs {
            out = mac_regex()
                .replace_all(&out, "[REDACTED_MAC]")
                .into_owned();
        }

        // 4. Non-loopback IPv4 (preserve 127.0.0.1 / 0.0.0.0 and obvious software/kernel versions)
        if self.config.redact_ips {
            let snapshot = out.clone();
            let mut result = String::with_capacity(snapshot.len());
            let mut last_end = 0usize;
            for m in ipv4_regex().find_iter(&snapshot) {
                result.push_str(&snapshot[last_end..m.start()]);
                let ip = m.as_str();
                if ip == "127.0.0.1"
                    || ip == "0.0.0.0"
                    || ip == "255.255.255.255"
                    || ip.starts_with("127.")
                    || looks_like_version_context(&snapshot, m.start(), m.end())
                {
                    result.push_str(ip);
                } else if ip.starts_with("100.") {
                    result.push_str("[REDACTED_OVERLAY_IP]");
                } else if ip.starts_with("192.168.")
                    || ip.starts_with("10.")
                    || ip.starts_with("172.")
                    || ip.starts_with("198.18.")
                {
                    result.push_str("[REDACTED_PRIVATE_IP]");
                } else {
                    result.push_str("[REDACTED_IP]");
                }
                last_end = m.end();
            }
            result.push_str(&snapshot[last_end..]);
            out = result;

            // Non-loopback IPv6 (skip short HH:MM:SS timestamps)
            out = ipv6_regex()
                .replace_all(&out, |caps: &regex::Captures| {
                    let s = &caps[0];
                    if s == "::1" || s == "::" {
                        return s.to_string();
                    }
                    let parts: Vec<&str> = s.split(':').collect();
                    if parts.len() == 3
                        && parts
                            .iter()
                            .all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_digit()))
                    {
                        return s.to_string();
                    }
                    if parts.len() >= 4 || s.contains("::") {
                        "[REDACTED_IPV6]".to_string()
                    } else {
                        s.to_string()
                    }
                })
                .into_owned();
        }

        out
    }

    pub fn redact_json<T: Serialize>(&self, value: &T) -> serde_json::Value {
        let raw = serde_json::to_value(value).unwrap_or(serde_json::Value::Null);
        self.redact_value(raw)
    }

    pub fn redact_value(&self, val: serde_json::Value) -> serde_json::Value {
        match val {
            serde_json::Value::String(s) => serde_json::Value::String(self.redact(&s)),
            serde_json::Value::Array(arr) => {
                serde_json::Value::Array(arr.into_iter().map(|v| self.redact_value(v)).collect())
            }
            serde_json::Value::Object(map) => serde_json::Value::Object(
                map.into_iter()
                    .map(|(k, v)| (k, self.redact_value(v)))
                    .collect(),
            ),
            other => other,
        }
    }
}

/// Checks if a shell command looks like a host-privacy probe that should be blocked in safe/MCP mode.
pub fn check_command_policy(cmd: &str) -> Result<(), String> {
    let lower = cmd.to_ascii_lowercase();
    let blocked_patterns = [
        "ipinfo.io",
        "ifconfig.me",
        "icanhazip.com",
        "api.ipify.org",
        "myip.ipip.net",
        "ip.sb",
        "flclash",
        "tailscale netcheck",
        "tailscale status",
        "get-netipaddress",
        "ipconfig /all",
    ];
    for pat in blocked_patterns {
        if lower.contains(pat) {
            return Err(format!(
                "Command blocked by WinBridge PrivacyGuard policy (matched restricted probe: `{}`)",
                pat
            ));
        }
    }
    Ok(())
}

/// Constant-time byte comparison to prevent timing side-channels on Bearer auth tokens.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_ips_host_and_keeps_loopback_timestamps_and_versions() {
        let guard = PrivacyGuard::new(PrivacyConfig {
            exact_redactions: vec![
                ExactRule {
                    pattern: "alpha".into(),
                    replacement: "<WIN_NODE>".into(),
                    case_insensitive: true,
                    word_boundary: None,
                },
                ExactRule {
                    pattern: "secretuser".into(),
                    replacement: "<USER>".into(),
                    case_insensitive: true,
                    word_boundary: None,
                },
            ],
            redact_ips: true,
            redact_macs: true,
            redact_secrets: true,
        });

        let sample = concat!(
            "12:34:56 host=alpha user=secretuser WorkingAlphaSet=123 ",
            "Linux alpha 6.6.87.2-microsoft-standard-WSL2 ",
            "Android emulator version 36.4.12.0 ",
            "nvidia_cudnn_cu12-9.5.1.17-py3 ",
            "pub=203.0.113.42 lan=192.168.1.50 ts=100.64.0.42 ",
            "local=127.0.0.1:15555 mac=aa:bb:cc:dd:ee:ff tok=Bearer abcdef1234567890"
        );
        let out = guard.redact(sample);
        assert!(out.contains("12:34:56"), "preserve timestamp: {out}");
        assert!(out.contains("127.0.0.1:15555"), "preserve loopback: {out}");
        assert!(out.contains("WorkingAlphaSet=123"), "word boundary must not corrupt identifiers: {out}");
        assert!(out.contains("6.6.87.2-microsoft-standard-WSL2"), "preserve WSL kernel version: {out}");
        assert!(out.contains("version 36.4.12.0"), "preserve software version: {out}");
        assert!(out.contains("cu12-9.5.1.17-py3"), "preserve wheel version: {out}");
        assert!(out.contains("host=<WIN_NODE>"), "redact exact host: {out}");
        assert!(out.contains("user=<USER>"), "redact exact user: {out}");
        assert!(!out.contains("203.0.113.42"), "must redact public IP: {out}");
        assert!(!out.contains("192.168.1.50"), "must redact private IP: {out}");
        assert!(!out.contains("100.64.0.42"), "must redact overlay IP: {out}");
        assert!(!out.contains("aa:bb:cc:dd:ee:ff"), "must redact MAC: {out}");
        assert!(!out.contains("abcdef1234567890"), "must redact token: {out}");
    }

    #[test]
    fn constant_time_eq_works() {
        assert!(constant_time_eq(b"secret123", b"secret123"));
        assert!(!constant_time_eq(b"secret123", b"secret124"));
        assert!(!constant_time_eq(b"short", b"longer"));
    }
}
