use crate::config::AgentConfig;
use crate::no_window::no_window;
use anyhow::{Context, Result};
use ignore::WalkBuilder;
use regex::RegexBuilder;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use tokio::process::Command;
use winbridge_core::{
    FsBinaryTransferResponse, FsEditRequest, FsEditResponse, FsEntry, FsListRequest,
    FsListResponse, FsReadRequest, FsReadResponse, FsSearchMatch, FsSearchRequest,
    FsSearchResponse, FsWriteRequest, FsWriteResponse,
};

async fn wsl_run(distro: &str, script: &str, stdin_bytes: Option<&[u8]>) -> Result<String> {
    let mut cmd = Command::new("wsl.exe");
    no_window(&mut cmd);
    cmd.args(["-d", distro, "--", "bash", "-lc", script]);
    if stdin_bytes.is_some() {
        cmd.stdin(std::process::Stdio::piped());
    }
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().context("failed to spawn wsl.exe")?;
    if let Some(bytes) = stdin_bytes {
        if let Some(mut stdin) = child.stdin.take() {
            use tokio::io::AsyncWriteExt;
            stdin.write_all(bytes).await?;
        }
    }
    let out = child.wait_with_output().await?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        anyhow::bail!("WSL command failed: {}", err.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub async fn fs_read(cfg: &AgentConfig, req: FsReadRequest) -> Result<FsReadResponse> {
    let content = if req.wsl {
        let p = cfg.is_wsl_path_allowed(&req.path)?;
        let distro = req
            .wsl_distro
            .as_deref()
            .unwrap_or(&cfg.wsl_default_distro);
        wsl_run(distro, &format!("cat {}", shell_quote(&p)), None).await?
    } else {
        let p = cfg.is_windows_path_allowed(&req.path)?;
        fs::read_to_string(&p).with_context(|| format!("failed to read {}", p.display()))?
    };

    let lines: Vec<&str> = content.lines().collect();
    let total_lines = lines.len();
    let start = req.start_line.unwrap_or(1).max(1);
    let end = req.end_line.unwrap_or(total_lines).min(total_lines);
    let slice = if start <= end && total_lines > 0 {
        lines[start - 1..end].join("\n")
    } else {
        String::new()
    };

    Ok(FsReadResponse {
        path: req.path,
        total_lines,
        start_line: start,
        end_line: end,
        content: slice,
    })
}

pub async fn fs_write(cfg: &AgentConfig, req: FsWriteRequest) -> Result<FsWriteResponse> {
    let bytes = req.content.as_bytes();
    if req.wsl {
        let p = cfg.is_wsl_path_allowed(&req.path)?;
        let distro = req
            .wsl_distro
            .as_deref()
            .unwrap_or(&cfg.wsl_default_distro);
        let op = if req.append { ">>" } else { ">" };
        let script = format!(
            "mkdir -p \"$(dirname {})\" && cat {} {}",
            shell_quote(&p),
            op,
            shell_quote(&p)
        );
        wsl_run(distro, &script, Some(bytes)).await?;
    } else {
        let p = cfg.is_windows_path_allowed(&req.path)?;
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        if req.append {
            let mut f = fs::OpenOptions::new().create(true).append(true).open(&p)?;
            f.write_all(bytes)?;
        } else {
            fs::write(&p, bytes)?;
        }
    }

    Ok(FsWriteResponse {
        path: req.path,
        bytes_written: bytes.len(),
    })
}

pub async fn fs_edit(cfg: &AgentConfig, req: FsEditRequest) -> Result<FsEditResponse> {
    if req.target.is_empty() {
        anyhow::bail!("target string cannot be empty");
    }
    let original = if req.wsl {
        let p = cfg.is_wsl_path_allowed(&req.path)?;
        let distro = req
            .wsl_distro
            .as_deref()
            .unwrap_or(&cfg.wsl_default_distro);
        wsl_run(distro, &format!("cat {}", shell_quote(&p)), None).await?
    } else {
        let p = cfg.is_windows_path_allowed(&req.path)?;
        fs::read_to_string(&p).with_context(|| format!("failed to read {}", p.display()))?
    };

    let count = original.matches(&req.target).count();
    if count == 0 {
        anyhow::bail!("target block not found in file");
    }
    if count > 1 && !req.replace_all {
        anyhow::bail!(
            "target block matched {} times; pass replace_all=true or include more surrounding context",
            count
        );
    }

    let updated = if req.replace_all {
        original.replace(&req.target, &req.replacement)
    } else {
        original.replacen(&req.target, &req.replacement, 1)
    };

    if req.wsl {
        let p = cfg.is_wsl_path_allowed(&req.path)?;
        let distro = req
            .wsl_distro
            .as_deref()
            .unwrap_or(&cfg.wsl_default_distro);
        wsl_run(
            distro,
            &format!("cat > {}", shell_quote(&p)),
            Some(updated.as_bytes()),
        )
        .await?;
    } else {
        let p = cfg.is_windows_path_allowed(&req.path)?;
        fs::write(&p, updated.as_bytes())?;
    }

    Ok(FsEditResponse {
        path: req.path,
        replacements: if req.replace_all { count } else { 1 },
    })
}

pub async fn fs_list(cfg: &AgentConfig, req: FsListRequest) -> Result<FsListResponse> {
    let max_depth = req.max_depth.unwrap_or(2).min(5);
    let mut entries = Vec::new();

    if req.wsl {
        let p = cfg.is_wsl_path_allowed(&req.path)?;
        let distro = req
            .wsl_distro
            .as_deref()
            .unwrap_or(&cfg.wsl_default_distro);
        let script = format!(
            "find {} -maxdepth {} -mindepth 1 -printf '%y\\t%s\\t%p\\n' | head -n 500",
            shell_quote(&p),
            max_depth
        );
        let out = wsl_run(distro, &script, None).await?;
        for line in out.lines() {
            let parts: Vec<&str> = line.splitn(3, '\t').collect();
            if parts.len() == 3 {
                let is_dir = parts[0] == "d";
                let size_bytes = parts[1].parse::<u64>().unwrap_or(0);
                let path = parts[2].to_string();
                let name = path.rsplit('/').next().unwrap_or(&path).to_string();
                entries.push(FsEntry {
                    name,
                    path,
                    is_dir,
                    size_bytes,
                });
            }
        }
    } else {
        let root = cfg.is_windows_path_allowed(&req.path)?;
        let walker = WalkBuilder::new(&root)
            .max_depth(Some(max_depth))
            .hidden(false)
            .git_ignore(true)
            .build();
        for dent in walker.flatten().skip(1) {
            if entries.len() >= 500 {
                break;
            }
            let meta = dent.metadata().ok();
            let is_dir = dent.file_type().map(|t| t.is_dir()).unwrap_or(false);
            let size_bytes = meta.map(|m| m.len()).unwrap_or(0);
            entries.push(FsEntry {
                name: dent.file_name().to_string_lossy().into_owned(),
                path: dent.path().to_string_lossy().into_owned(),
                is_dir,
                size_bytes,
            });
        }
    }

    Ok(FsListResponse {
        path: req.path,
        entries,
    })
}

pub async fn fs_search(cfg: &AgentConfig, req: FsSearchRequest) -> Result<FsSearchResponse> {
    let max_results = req.max_results.unwrap_or(100).min(500);

    if req.wsl {
        let p = cfg.is_wsl_path_allowed(&req.path)?;
        let distro = req
            .wsl_distro
            .as_deref()
            .unwrap_or(&cfg.wsl_default_distro);
        let icase = if req.case_sensitive { "" } else { "-i" };
        let glob_rg = req
            .glob
            .as_deref()
            .map(|g| format!("-g {}", shell_quote(g)))
            .unwrap_or_default();
        let glob_grep = req
            .glob
            .as_deref()
            .map(|g| format!("--include={}", shell_quote(g)))
            .unwrap_or_default();
        let script = format!(
            "if command -v rg >/dev/null 2>&1; then rg -n --no-heading --color=never {icase} {glob_rg} -m {max_results} -- {pat} {root} | head -n {lim}; else grep -rnE {icase} {glob_grep} -- {pat} {root} 2>/dev/null | head -n {lim}; fi || true",
            icase = icase,
            glob_rg = glob_rg,
            glob_grep = glob_grep,
            max_results = max_results,
            lim = max_results + 1,
            pat = shell_quote(&req.pattern),
            root = shell_quote(&p),
        );
        let out = wsl_run(distro, &script, None).await?;
        let mut matches = Vec::new();
        let mut truncated = false;
        for line in out.lines() {
            let mut parts = line.splitn(3, ':');
            if let (Some(fp), Some(ln), Some(txt)) = (parts.next(), parts.next(), parts.next()) {
                if matches.len() >= max_results {
                    truncated = true;
                    break;
                }
                let snippet = if txt.len() > 240 {
                    format!("{}...", &txt[..240])
                } else {
                    txt.to_string()
                };
                matches.push(FsSearchMatch {
                    path: fp.to_string(),
                    line: ln.parse::<usize>().unwrap_or(0),
                    text: snippet,
                });
            }
        }
        return Ok(FsSearchResponse { matches, truncated });
    }

    let root = cfg.is_windows_path_allowed(&req.path)?;
    let re = RegexBuilder::new(&req.pattern)
        .case_insensitive(!req.case_sensitive)
        .build()
        .context("invalid search regex")?;
    let glob_filter = req.glob.clone();

    tokio::task::spawn_blocking(move || {
        let mut matches = Vec::new();
        let mut truncated = false;
        let walker = WalkBuilder::new(&root)
            .hidden(false)
            .git_ignore(true)
            .build();

        for dent in walker.flatten() {
            if !dent.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            let path = dent.path();
            if let Some(ref g) = glob_filter {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                let ext_pat = g.trim_start_matches('*').to_ascii_lowercase();
                if !ext_pat.is_empty() && !name.ends_with(&ext_pat) {
                    continue;
                }
            }
            if let Ok(meta) = dent.metadata() {
                if meta.len() > 4 * 1024 * 1024 {
                    continue;
                }
            }
            let Ok(text) = fs::read_to_string(path) else {
                continue;
            };
            for (idx, line) in text.lines().enumerate() {
                if re.is_match(line) {
                    let snippet = if line.len() > 240 {
                        format!("{}...", &line[..240])
                    } else {
                        line.to_string()
                    };
                    matches.push(FsSearchMatch {
                        path: path.to_string_lossy().into_owned(),
                        line: idx + 1,
                        text: snippet,
                    });
                    if matches.len() >= max_results {
                        truncated = true;
                        return Ok(FsSearchResponse { matches, truncated });
                    }
                }
            }
        }
        Ok(FsSearchResponse { matches, truncated })
    })
    .await?
}

pub async fn fs_upload_zstd(
    cfg: &AgentConfig,
    path: &str,
    compressed_body: Vec<u8>,
) -> Result<FsBinaryTransferResponse> {
    let dest = cfg.is_windows_path_allowed(path)?;
    let raw = tokio::task::spawn_blocking(move || zstd::decode_all(&compressed_body[..])).await??;
    let mut hasher = Sha256::new();
    hasher.update(&raw);
    let sha256 = hex::encode(hasher.finalize());
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let bytes = raw.len();
    tokio::fs::write(&dest, &raw).await?;
    Ok(FsBinaryTransferResponse {
        ok: true,
        path: path.to_string(),
        bytes,
        sha256,
    })
}

pub async fn fs_download_zstd(cfg: &AgentConfig, path: &str) -> Result<(Vec<u8>, String, usize)> {
    let src = cfg.is_windows_path_allowed(path)?;
    let raw = tokio::fs::read(&src)
        .await
        .with_context(|| format!("failed to read {}", src.display()))?;
    let raw_len = raw.len();
    let mut hasher = Sha256::new();
    hasher.update(&raw);
    let sha256 = hex::encode(hasher.finalize());
    let compressed = tokio::task::spawn_blocking(move || zstd::encode_all(&raw[..], 3)).await??;
    Ok((compressed, sha256, raw_len))
}
