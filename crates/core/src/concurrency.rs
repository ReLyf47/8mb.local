use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sysinfo::{MemoryRefreshKind, RefreshKind, System};
use tokio::sync::Notify;

use crate::error::{CoreError, CoreResult};
use crate::hw::{NvidiaGpuInfo, nvidia_inventory};

pub const MAX_AUTO_CONCURRENCY: usize = 12;
pub const GPU_MEMORY_HEADROOM_MB: u64 = 2048;
pub const GPU_MEMORY_PER_JOB_MB: u64 = 512;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkerConcurrencyMode {
    Auto,
    Manual(usize),
}

impl WorkerConcurrencyMode {
    pub fn parse(raw: &str) -> Self {
        let lower = raw.trim().to_ascii_lowercase();
        if lower.is_empty() || matches!(lower.as_str(), "auto" | "automatic" | "system") {
            Self::Auto
        } else if let Ok(n) = lower.parse::<usize>() {
            Self::Manual(n.clamp(1, 20))
        } else {
            Self::Auto
        }
    }

    pub fn as_config_str(&self) -> String {
        match self {
            Self::Auto => "auto".into(),
            Self::Manual(n) => n.to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerConcurrencyDetails {
    pub mode: String,
    pub configured: String,
    pub concurrency: usize,
    pub max_auto_concurrency: usize,
    pub gpu_detected: bool,
    pub gpu_name: Option<String>,
    pub gpu_total_vram_mb: Option<u64>,
    pub gpu_free_vram_mb: Option<u64>,
}

fn consumer_nvenc_cap(gpu: &NvidiaGpuInfo) -> Option<usize> {
    let name = gpu.name.to_ascii_lowercase();
    if name.is_empty() {
        return None;
    }
    if [
        "quadro",
        "tesla",
        "l4",
        "l40",
        "a10",
        "a40",
        "a100",
        "h100",
        "h200",
        "rtx a",
        "rtx pro",
        "ada generation",
    ]
    .iter()
    .any(|tok| name.contains(tok))
    {
        return None;
    }
    let is_geforce = name.contains("geforce");
    let has_driver = gpu.driver_version.as_ref().is_some_and(|d| !d.is_empty());
    if !is_geforce && !(has_driver && (name.contains("gtx") || name.contains("rtx"))) {
        return None;
    }
    let major = gpu
        .driver_version
        .as_deref()
        .and_then(|d| d.split('.').next())
        .and_then(|m| m.parse::<u32>().ok());
    match major {
        Some(m) if m >= 550 => Some(8),
        Some(_) => Some(5),
        None => Some(6),
    }
}

fn gpu_total_limit(total_mb: u64) -> usize {
    let total_gb = total_mb as f64 / 1024.0;
    if total_gb >= 14.0 {
        MAX_AUTO_CONCURRENCY
    } else if total_gb >= 8.0 {
        MAX_AUTO_CONCURRENCY.min(8)
    } else if total_gb >= 4.0 {
        MAX_AUTO_CONCURRENCY.min(4)
    } else {
        2
    }
}

fn available_ram_limit(available_gb: f64, gpu: bool) -> usize {
    let per_job_gb = if gpu { 1.5 } else { 2.0 };
    ((available_gb / per_job_gb).floor() as usize).max(1)
}

fn host_cpu_and_ram() -> (usize, f64) {
    let physical = System::physical_core_count()
        .ok()
        .filter(|&c| c > 0)
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(2)
        });
    let mut sys = System::new_with_specifics(
        RefreshKind::nothing().with_memory(MemoryRefreshKind::everything()),
    )
    .unwrap_or_else(|_| {
        System::new_with_specifics(RefreshKind::nothing()).expect("sysinfo fallback")
    });
    sys.refresh_memory();
    let avail_gb = (sys.available_memory() as f64 / (1024.0 * 1024.0 * 1024.0)).max(0.25);
    (physical, avail_gb)
}

pub fn auto_worker_concurrency_with_gpus(gpus: &[NvidiaGpuInfo]) -> usize {
    let (physical_cpus, available_gb) = host_cpu_and_ram();
    if let Some(gpu) = gpus.iter().max_by_key(|g| g.memory_total_mb) {
        let tier_limit = gpu_total_limit(gpu.memory_total_mb);
        let live_vram_limit = if gpu.memory_free_mb > 0 {
            ((gpu.memory_free_mb.saturating_sub(GPU_MEMORY_HEADROOM_MB)) / GPU_MEMORY_PER_JOB_MB)
                .max(1) as usize
        } else {
            tier_limit
        };
        let memory_limit = available_ram_limit(available_gb, true);
        let mut limit = MAX_AUTO_CONCURRENCY
            .min(tier_limit)
            .min(live_vram_limit)
            .min(memory_limit);
        if let Some(cap) = consumer_nvenc_cap(gpu) {
            limit = limit.min(cap);
        }
        return limit.max(1);
    }

    let cpu_limit = (physical_cpus / 4).max(1);
    let memory_limit = available_ram_limit(available_gb, false);
    MAX_AUTO_CONCURRENCY.min(cpu_limit).min(memory_limit).max(1)
}

pub fn resolve_worker_concurrency(configured: &str) -> usize {
    match WorkerConcurrencyMode::parse(configured) {
        WorkerConcurrencyMode::Manual(n) => n,
        WorkerConcurrencyMode::Auto => auto_worker_concurrency_with_gpus(&nvidia_inventory()),
    }
}

pub fn worker_concurrency_details(configured: &str) -> WorkerConcurrencyDetails {
    let mode = WorkerConcurrencyMode::parse(configured);
    let gpus = nvidia_inventory();
    let primary = gpus.iter().max_by_key(|g| g.memory_total_mb);
    let concurrency = match mode {
        WorkerConcurrencyMode::Manual(n) => n,
        WorkerConcurrencyMode::Auto => auto_worker_concurrency_with_gpus(&gpus),
    };
    WorkerConcurrencyDetails {
        mode: match mode {
            WorkerConcurrencyMode::Auto => "auto".into(),
            WorkerConcurrencyMode::Manual(_) => "manual".into(),
        },
        configured: mode.as_config_str(),
        concurrency,
        max_auto_concurrency: MAX_AUTO_CONCURRENCY,
        gpu_detected: !gpus.is_empty(),
        gpu_name: primary.map(|g| g.name.clone()),
        gpu_total_vram_mb: primary.map(|g| g.memory_total_mb),
        gpu_free_vram_mb: primary.map(|g| g.memory_free_mb),
    }
}

pub struct AdaptiveConcurrencyGate {
    configured: RwLock<String>,
    active: AtomicUsize,
    cached_limit: RwLock<(usize, Instant)>,
    notify: Notify,
}

pub struct EncodeSlotPermit {
    gate: Arc<AdaptiveConcurrencyGate>,
}

impl Drop for EncodeSlotPermit {
    fn drop(&mut self) {
        self.gate.active.fetch_sub(1, Ordering::SeqCst);
        self.gate.notify.notify_waiters();
    }
}

impl AdaptiveConcurrencyGate {
    pub fn new(configured: String) -> Arc<Self> {
        let initial = resolve_worker_concurrency(&configured);
        Arc::new(Self {
            configured: RwLock::new(configured),
            active: AtomicUsize::new(0),
            cached_limit: RwLock::new((initial, Instant::now())),
            notify: Notify::new(),
        })
    }

    pub fn set_configured(&self, configured: String) {
        if let Ok(mut cfg) = self.configured.write() {
            *cfg = configured.clone();
        }
        let fresh = resolve_worker_concurrency(&configured);
        if let Ok(mut cache) = self.cached_limit.write() {
            *cache = (fresh, Instant::now());
        }
        self.notify.notify_waiters();
    }

    pub fn active_count(&self) -> usize {
        self.active.load(Ordering::SeqCst)
    }

    pub fn current_limit(&self) -> usize {
        if let Ok(cache) = self.cached_limit.read()
            && cache.1.elapsed() < Duration::from_secs(5)
        {
            return cache.0.max(1);
        }
        let cfg = self
            .configured
            .read()
            .map(|c| c.clone())
            .unwrap_or_else(|_| "auto".into());
        let fresh = resolve_worker_concurrency(&cfg).max(1);
        if let Ok(mut cache) = self.cached_limit.write() {
            *cache = (fresh, Instant::now());
        }
        fresh
    }

    pub async fn acquire<F>(self: &Arc<Self>, is_cancelled: F) -> CoreResult<EncodeSlotPermit>
    where
        F: Fn() -> bool,
    {
        loop {
            if is_cancelled() {
                return Err(CoreError::Canceled(
                    "Job canceled while waiting for an encode slot".into(),
                ));
            }
            let limit = self.current_limit();
            let current = self.active.load(Ordering::SeqCst);
            if current < limit
                && self
                    .active
                    .compare_exchange(current, current + 1, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
            {
                if is_cancelled() {
                    self.active.fetch_sub(1, Ordering::SeqCst);
                    self.notify.notify_waiters();
                    return Err(CoreError::Canceled(
                        "Job canceled while waiting for an encode slot".into(),
                    ));
                }
                return Ok(EncodeSlotPermit {
                    gate: Arc::clone(self),
                });
            }
            let _ = tokio::time::timeout(Duration::from_millis(150), self.notify.notified()).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ge_force_driver_cap_matches_policy() {
        let gpus = vec![NvidiaGpuInfo {
            name: "NVIDIA GeForce RTX 3050 Laptop GPU".into(),
            memory_total_mb: 4096,
            memory_free_mb: 3800,
            driver_version: Some("620.73.04".into()),
        }];
        let limit = auto_worker_concurrency_with_gpus(&gpus);
        assert!((1..=4).contains(&limit));
    }
}
