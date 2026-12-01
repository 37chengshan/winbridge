use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::Mutex as AsyncMutex;
use winbridge_core::{LockAcquireRequest, LockInfo, LockReleaseRequest};

struct ActiveLease {
    resource: String,
    owner: String,
    reason: String,
    acquired_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
}

#[derive(Clone, Default)]
pub struct LeaseManager {
    leases: Arc<Mutex<HashMap<String, ActiveLease>>>,
    path_locks: Arc<Mutex<HashMap<String, Arc<AsyncMutex<()>>>>>,
    emu_locks: Arc<Mutex<HashMap<String, Arc<AsyncMutex<()>>>>>,
}

impl LeaseManager {
    fn purge_expired(map: &mut HashMap<String, ActiveLease>, now: DateTime<Utc>) {
        map.retain(|_, v| v.expires_at > now);
    }

    pub fn acquire(&self, req: LockAcquireRequest) -> Result<LockInfo> {
        let resource = req.resource.trim().to_ascii_lowercase();
        let owner = req.owner.trim().to_string();
        if resource.is_empty() || owner.is_empty() {
            anyhow::bail!("resource and owner must be non-empty");
        }
        let ttl = req.ttl_secs.unwrap_or(300).clamp(15, 3600) as i64;
        let now = Utc::now();
        let expires_at = now + Duration::seconds(ttl);

        let mut map = self.leases.lock().unwrap();
        Self::purge_expired(&mut map, now);

        if let Some(existing) = map.get(&resource) {
            if existing.owner != owner {
                let rem = (existing.expires_at - now).num_seconds().max(0);
                anyhow::bail!(
                    "CONFLICT: resource `{}` is currently leased by `{}` ({}s remaining, reason: `{}`). Wait, coordinate, or use another instance (e.g. MuMu --index 1).",
                    resource,
                    existing.owner,
                    rem,
                    existing.reason
                );
            }
        }

        let lease = ActiveLease {
            resource: resource.clone(),
            owner: owner.clone(),
            reason: req.reason.unwrap_or_default(),
            acquired_at: now,
            expires_at,
        };
        let info = to_info(&lease, now);
        map.insert(resource, lease);
        Ok(info)
    }

    pub fn release(&self, req: LockReleaseRequest) -> Result<bool> {
        let resource = req.resource.trim().to_ascii_lowercase();
        let now = Utc::now();
        let mut map = self.leases.lock().unwrap();
        Self::purge_expired(&mut map, now);

        if let Some(existing) = map.get(&resource) {
            if !req.force && existing.owner != req.owner {
                anyhow::bail!(
                    "CONFLICT: cannot release `{}` owned by `{}` (pass force=true only if confirmed stale)",
                    resource,
                    existing.owner
                );
            }
            map.remove(&resource);
            return Ok(true);
        }
        Ok(false)
    }

    pub fn list(&self) -> Vec<LockInfo> {
        let now = Utc::now();
        let mut map = self.leases.lock().unwrap();
        Self::purge_expired(&mut map, now);
        let mut out: Vec<LockInfo> = map.values().map(|l| to_info(l, now)).collect();
        out.sort_by(|a, b| a.resource.cmp(&b.resource));
        out
    }

    /// Checks whether `owner` is allowed to mutate a resource (allows if unleased or owned by same owner).
    pub fn check_access(&self, resource: &str, owner: Option<&str>) -> Result<()> {
        let key = resource.trim().to_ascii_lowercase();
        let now = Utc::now();
        let mut map = self.leases.lock().unwrap();
        Self::purge_expired(&mut map, now);
        if let Some(existing) = map.get(&key) {
            if owner != Some(existing.owner.as_str()) {
                let rem = (existing.expires_at - now).num_seconds().max(0);
                anyhow::bail!(
                    "CONFLICT: resource `{}` is leased by `{}` ({}s remaining, reason: `{}`). Acquire a different resource/instance or wait.",
                    key,
                    existing.owner,
                    rem,
                    existing.reason
                );
            }
        }
        Ok(())
    }

    /// Returns a per-path async mutex to serialize concurrent writes/edits to the same file.
    pub fn path_mutex(&self, path: &str) -> Arc<AsyncMutex<()>> {
        let key = path.replace('/', "\\").to_ascii_lowercase();
        let mut map = self.path_locks.lock().unwrap();
        map.entry(key)
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    /// Returns a per-emulator-serial async mutex to serialize concurrent installs/ADB writes.
    pub fn emu_mutex(&self, serial: &str) -> Arc<AsyncMutex<()>> {
        let key = serial.trim().to_ascii_lowercase();
        let mut map = self.emu_locks.lock().unwrap();
        map.entry(key)
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }
}

fn to_info(l: &ActiveLease, now: DateTime<Utc>) -> LockInfo {
    LockInfo {
        resource: l.resource.clone(),
        owner: l.owner.clone(),
        reason: l.reason.clone(),
        acquired_at: l.acquired_at.to_rfc3339(),
        expires_at: l.expires_at.to_rfc3339(),
        ttl_remaining_secs: (l.expires_at - now).num_seconds().max(0) as u64,
    }
}
