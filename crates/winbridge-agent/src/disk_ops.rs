use anyhow::Result;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;
use winbridge_core::{DiskAuditRequest, DiskAuditResponse, DiskItem, DriveSummary};

fn dir_size_fast(path: &Path) -> u64 {
    let mut total = 0u64;
    for entry in WalkDir::new(path).into_iter().flatten() {
        if entry.file_type().is_file() {
            if let Ok(meta) = entry.metadata() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

pub async fn run_disk_audit(req: DiskAuditRequest) -> Result<DiskAuditResponse> {
    tokio::task::spawn_blocking(move || {
        let drives_to_scan = if req.drives.is_empty() {
            vec![
                r"C:\".to_string(),
                r"D:\".to_string(),
                r"E:\".to_string(),
                r"F:\".to_string(),
            ]
        } else {
            req.drives
        };
        let min_bytes = req.min_large_file_mb * 1024 * 1024;
        let mut summaries = Vec::new();

        for d in drives_to_scan {
            let root = PathBuf::from(&d);
            if !root.exists() {
                continue;
            }
            let mut top_dirs = Vec::new();
            let mut large_files = Vec::new();

            if let Ok(read_dir) = std::fs::read_dir(&root) {
                for entry in read_dir.flatten() {
                    let path = entry.path();
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.eq_ignore_ascii_case("System Volume Information")
                        || name.eq_ignore_ascii_case("$Recycle.Bin")
                    {
                        continue;
                    }
                    if path.is_dir() {
                        let mut dir_bytes = 0u64;
                        for sub in WalkDir::new(&path).into_iter().flatten() {
                            if sub.file_type().is_file() {
                                if let Ok(meta) = sub.metadata() {
                                    let len = meta.len();
                                    dir_bytes = dir_bytes.saturating_add(len);
                                    if len >= min_bytes {
                                        large_files.push(DiskItem {
                                            path: sub.path().to_string_lossy().into_owned(),
                                            size_bytes: len,
                                            category: "large_file".to_string(),
                                        });
                                    }
                                }
                            }
                        }
                        if dir_bytes >= 256 * 1024 * 1024 {
                            top_dirs.push(DiskItem {
                                path: path.to_string_lossy().into_owned(),
                                size_bytes: dir_bytes,
                                category: "top_dir".to_string(),
                            });
                        }
                    } else if let Ok(meta) = entry.metadata() {
                        if meta.len() >= min_bytes {
                            large_files.push(DiskItem {
                                path: path.to_string_lossy().into_owned(),
                                size_bytes: meta.len(),
                                category: "root_file".to_string(),
                            });
                        }
                    }
                }
            }

            top_dirs.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes));
            top_dirs.truncate(20);
            large_files.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes));
            large_files.truncate(30);

            summaries.push(DriveSummary {
                drive: d,
                total_bytes: 0,
                free_bytes: 0,
                top_dirs,
                large_files,
            });
        }

        // Probe well-known Windows dev & app cache locations
        let mut known_caches = Vec::new();
        let userprofile = std::env::var("USERPROFILE").unwrap_or_default();
        let localapp = std::env::var("LOCALAPPDATA").unwrap_or_default();
        let appdata = std::env::var("APPDATA").unwrap_or_default();

        let candidates: Vec<(String, &str)> = vec![
            (format!(r"{}\Temp", localapp), "temp_cache"),
            (r"C:\Windows\Temp".to_string(), "temp_cache"),
            (r"C:\Windows\SoftwareDistribution\Download".to_string(), "windows_update_cache"),
            (format!(r"{}\Android\Sdk", localapp), "android_sdk"),
            (format!(r"{}\.android", userprofile), "android_avd_cache"),
            (format!(r"{}\.gradle", userprofile), "gradle_cache"),
            (format!(r"{}\.m2", userprofile), "maven_cache"),
            (format!(r"{}\.cargo", userprofile), "cargo_cache"),
            (format!(r"{}\.rustup", userprofile), "rustup_toolchain"),
            (format!(r"{}\pip\Cache", localapp), "pip_cache"),
            (format!(r"{}\uv\cache", localapp), "uv_cache"),
            (format!(r"{}\npm-cache", localapp), "npm_cache"),
            (format!(r"{}\pnpm\store", localapp), "pnpm_cache"),
            (format!(r"{}\Docker", localapp), "docker_wsl_vhdx"),
            (format!(r"{}\Packages", localapp), "uwp_wsl_packages"),
            (format!(r"{}\Google\Chrome\User Data", localapp), "browser_cache"),
            (format!(r"{}\Microsoft\Edge\User Data", localapp), "browser_cache"),
            (format!(r"{}\JetBrains", localapp), "ide_cache"),
            (format!(r"{}\Code\Cache", appdata), "ide_cache"),
            (format!(r"{}\Documents\WeChat Files", userprofile), "wechat_data"),
            (format!(r"{}\Documents\Tencent Files", userprofile), "qq_data"),
            (format!(r"{}\Downloads", userprofile), "downloads"),
            (format!(r"{}\Desktop", userprofile), "desktop"),
            (r"C:\ProgramData\Package Cache".to_string(), "installer_cache"),
        ];

        for (p_str, cat) in candidates {
            let p = PathBuf::from(&p_str);
            if p.exists() {
                let sz = dir_size_fast(&p);
                if sz >= 50 * 1024 * 1024 {
                    known_caches.push(DiskItem {
                        path: p_str,
                        size_bytes: sz,
                        category: cat.to_string(),
                    });
                }
            }
        }
        known_caches.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes));

        Ok(DiskAuditResponse {
            drives: summaries,
            known_caches,
        })
    })
    .await?
}
