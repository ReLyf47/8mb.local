use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::Utc;
use tokio::runtime::Runtime;
use tokio::sync::mpsc;

use crate::concurrency::{
    AdaptiveConcurrencyGate, WorkerConcurrencyDetails, worker_concurrency_details,
};
use crate::error::CoreError;
use crate::folder_watch::{FolderWatchService, FolderWatchStatus};
use crate::history::{HistoryEntry, HistoryStore};
use crate::hw::{HwInfo, SystemCapabilities, detect_hw_and_validate, enabled_codecs_for_ui};
use crate::pipeline::{
    CompressJobConfig, JobResultStats, JobTelemetry, JobUpdate, resolve_output_path,
    run_compression_job,
};
use crate::settings::{AppSettings, FolderWatchConfig, PresetProfile};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    Queued,
    Running,
    Completed,
    Failed,
    Canceled,
}

impl JobState {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Canceled)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Running => "Running",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
            Self::Canceled => "Canceled",
        }
    }
}

#[derive(Debug, Clone)]
pub struct JobRecord {
    pub task_id: String,
    pub filename: String,
    pub input_path: PathBuf,
    pub output_path: PathBuf,
    pub target_mb: f64,
    pub requested_codec: String,
    pub state: JobState,
    pub progress: f32,
    pub phase: String,
    pub eta_seconds: Option<f64>,
    pub speed_x: Option<f64>,
    pub created_at: f64,
    pub started_at: Option<f64>,
    pub completed_at: Option<f64>,
    pub original_size_bytes: u64,
    pub final_size_bytes: Option<u64>,
    pub error: Option<String>,
    pub telemetry: Option<JobTelemetry>,
    pub logs: VecDeque<String>,
    pub batch_id: Option<String>,
    cancel_flag: Arc<AtomicBool>,
}

impl JobRecord {
    pub fn cancel(&self) {
        self.cancel_flag.store(true, Ordering::SeqCst);
    }
}

#[derive(Debug, Clone)]
pub enum EngineEvent {
    HardwareUpdated,
    JobUpdated(String),
    JobFinished(String),
    HistoryUpdated,
    SettingsUpdated,
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub struct CompressionEngine {
    data_dir: PathBuf,
    runtime: Runtime,
    hw_info: RwLock<HwInfo>,
    hw_probing: AtomicBool,
    sys_caps: RwLock<SystemCapabilities>,
    settings: RwLock<AppSettings>,
    history_store: HistoryStore,
    history: RwLock<Vec<HistoryEntry>>,
    jobs: RwLock<BTreeMap<String, JobRecord>>,
    job_order: RwLock<Vec<String>>,
    gate: Arc<AdaptiveConcurrencyGate>,
    folder_watch: Arc<FolderWatchService>,
    event_tx: mpsc::UnboundedSender<EngineEvent>,
    event_rx: Mutex<mpsc::UnboundedReceiver<EngineEvent>>,
    wakeup: RwLock<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl CompressionEngine {
    pub fn new(data_dir: PathBuf) -> Arc<Self> {
        let _ = std::fs::create_dir_all(&data_dir);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("8mb-engine")
            .build()
            .expect("failed to start tokio runtime");

        let settings = AppSettings::load(&data_dir);
        let history_store = HistoryStore::new(&data_dir);
        let history = history_store.load();
        let gate = AdaptiveConcurrencyGate::new(settings.worker_concurrency.clone());
        let sys_caps = SystemCapabilities::collect();
        let folder_watch = FolderWatchService::new(&data_dir);
        let (event_tx, event_rx) = mpsc::unbounded_channel();

        let engine = Arc::new(Self {
            data_dir,
            runtime,
            hw_info: RwLock::new(HwInfo::default()),
            hw_probing: AtomicBool::new(true),
            sys_caps: RwLock::new(sys_caps),
            settings: RwLock::new(settings.clone()),
            history_store,
            history: RwLock::new(history),
            jobs: RwLock::new(BTreeMap::new()),
            job_order: RwLock::new(Vec::new()),
            gate,
            folder_watch: Arc::clone(&folder_watch),
            event_tx,
            event_rx: Mutex::new(event_rx),
            wakeup: RwLock::new(None),
        });

        engine.refresh_hardware_async();
        if settings.folder_watch.enabled {
            folder_watch.reload(Arc::clone(&engine), settings.folder_watch);
        }
        engine
    }

    pub fn runtime(&self) -> &Runtime {
        &self.runtime
    }

    pub fn spawn<F>(&self, fut: F) -> tokio::task::JoinHandle<F::Output>
    where
        F: std::future::Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.runtime.spawn(fut)
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn set_wakeup(&self, cb: Arc<dyn Fn() + Send + Sync>) {
        if let Ok(mut w) = self.wakeup.write() {
            *w = Some(cb);
        }
    }

    fn notify_ui(&self, event: EngineEvent) {
        let _ = self.event_tx.send(event);
        if let Ok(w) = self.wakeup.read()
            && let Some(cb) = w.as_ref()
        {
            cb();
        }
    }

    pub fn drain_events(&self) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        if let Ok(mut rx) = self.event_rx.lock() {
            while let Ok(ev) = rx.try_recv() {
                out.push(ev);
            }
        }
        out
    }

    pub fn is_hw_probing(&self) -> bool {
        self.hw_probing.load(Ordering::Relaxed)
    }

    pub fn hw_info(&self) -> HwInfo {
        self.hw_info.read().map(|h| h.clone()).unwrap_or_default()
    }

    pub fn system_caps(&self) -> SystemCapabilities {
        self.sys_caps
            .read()
            .map(|c| c.clone())
            .unwrap_or_else(|_| SystemCapabilities::collect())
    }

    pub fn concurrency_details(&self) -> WorkerConcurrencyDetails {
        let cfg = self
            .settings
            .read()
            .map(|s| s.worker_concurrency.clone())
            .unwrap_or_else(|_| "auto".into());
        worker_concurrency_details(&cfg)
    }

    pub fn active_slots(&self) -> (usize, usize) {
        (self.gate.active_count(), self.gate.current_limit())
    }

    pub fn enabled_codecs(&self) -> Vec<String> {
        let hw = self.hw_info();
        let vis = self
            .settings
            .read()
            .map(|s| s.codec_visibility.clone())
            .unwrap_or_default();
        enabled_codecs_for_ui(&hw, &vis)
    }

    pub fn refresh_hardware_async(self: &Arc<Self>) {
        self.hw_probing.store(true, Ordering::SeqCst);
        let engine = Arc::clone(self);
        self.runtime.spawn_blocking(move || {
            let caps = SystemCapabilities::collect();
            let hw = detect_hw_and_validate();
            if let Ok(mut guard) = engine.sys_caps.write() {
                *guard = caps;
            }
            if let Ok(mut guard) = engine.hw_info.write() {
                *guard = hw;
            }
            engine.hw_probing.store(false, Ordering::SeqCst);
            engine.notify_ui(EngineEvent::HardwareUpdated);
        });
    }

    pub fn settings(&self) -> AppSettings {
        self.settings.read().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn update_settings<F>(self: &Arc<Self>, mutator: F) -> crate::error::CoreResult<AppSettings>
    where
        F: FnOnce(&mut AppSettings),
    {
        let mut next = self.settings();
        let old_fw = next.folder_watch.clone();
        mutator(&mut next);
        next.save(&self.data_dir)?;
        self.gate.set_configured(next.worker_concurrency.clone());
        let fw_changed =
            serde_json::to_string(&old_fw).ok() != serde_json::to_string(&next.folder_watch).ok();
        if fw_changed {
            self.folder_watch
                .reload(Arc::clone(self), next.folder_watch.clone());
        }
        if let Ok(mut guard) = self.settings.write() {
            *guard = next.clone();
        }
        self.notify_ui(EngineEvent::SettingsUpdated);
        Ok(next)
    }

    pub fn upsert_preset_profile(
        self: &Arc<Self>,
        profile: PresetProfile,
        set_as_default: bool,
    ) -> crate::error::CoreResult<AppSettings> {
        let name = profile.name.trim().to_string();
        if name.is_empty() {
            return Err(CoreError::InvalidInput(
                "Preset name cannot be empty".into(),
            ));
        }
        self.update_settings(|s| {
            if let Some(existing) = s.preset_profiles.iter_mut().find(|p| p.name == name) {
                *existing = profile;
            } else {
                s.preset_profiles.push(profile);
            }
            if set_as_default {
                s.default_preset = name;
            }
        })
    }

    pub fn history(&self) -> Vec<HistoryEntry> {
        self.history.read().map(|h| h.clone()).unwrap_or_default()
    }

    pub fn delete_history_entry(&self, task_id: &str) {
        if let Ok(updated) = self.history_store.delete(task_id) {
            if let Ok(mut guard) = self.history.write() {
                *guard = updated;
            }
            self.notify_ui(EngineEvent::HistoryUpdated);
        }
    }

    pub fn clear_history(&self) {
        if self.history_store.clear().is_ok() {
            if let Ok(mut guard) = self.history.write() {
                guard.clear();
            }
            self.notify_ui(EngineEvent::HistoryUpdated);
        }
    }

    pub fn folder_watch_status(&self) -> FolderWatchStatus {
        self.folder_watch.status()
    }

    pub fn update_folder_watch(
        self: &Arc<Self>,
        mut cfg: FolderWatchConfig,
    ) -> crate::error::CoreResult<AppSettings> {
        if cfg.enabled {
            let in_p = Path::new(cfg.input_folder.trim());
            if !in_p.is_absolute() || !in_p.is_dir() {
                return Err(CoreError::InvalidInput(
                    "Folder Watch input folder must be an existing absolute directory".into(),
                ));
            }
            if cfg.output_mode == crate::settings::FolderWatchOutputMode::SpecificFolder {
                let out_p = Path::new(cfg.output_folder.trim());
                if !out_p.is_absolute() || !out_p.is_dir() {
                    return Err(CoreError::InvalidInput(
                        "Folder Watch output folder must be an existing absolute directory".into(),
                    ));
                }
            }
            if cfg.existing_files == crate::settings::ExistingFilesPolicy::NewOnly
                && cfg.baseline_ts <= 0.0
            {
                cfg.baseline_ts = now_secs();
            }
        }
        self.update_settings(|s| {
            s.folder_watch = cfg;
        })
    }

    pub fn submit_job(self: &Arc<Self>, config: CompressJobConfig) -> String {
        self.submit_job_with_batch(config, None)
    }

    pub fn submit_job_with_batch(
        self: &Arc<Self>,
        mut config: CompressJobConfig,
        batch_id: Option<String>,
    ) -> String {
        let task_id = uuid::Uuid::new_v4().to_string();
        let settings = self.settings();
        if config.output_dir.is_none()
            && config.output_path.is_none()
            && settings.output_mode == crate::settings::OutputMode::CustomDir
            && !settings.custom_output_dir.trim().is_empty()
        {
            config.output_dir = Some(PathBuf::from(settings.custom_output_dir.trim()));
        }

        let output_path = config.output_path.clone().unwrap_or_else(|| {
            resolve_output_path(
                &config.input_path,
                config.output_dir.as_deref(),
                &task_id,
                config.container,
                config.audio_only,
            )
        });
        config.output_path = Some(output_path.clone());

        let filename = config
            .input_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("video")
            .to_string();
        let orig_size = std::fs::metadata(&config.input_path)
            .map(|m| m.len())
            .unwrap_or(0);
        let target_mb = match config.target {
            crate::pipeline::TargetMode::SizeMb(mb) => mb,
            crate::pipeline::TargetMode::VideoBitrateKbps(_) => 0.0,
        };
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let record = JobRecord {
            task_id: task_id.clone(),
            filename,
            input_path: config.input_path.clone(),
            output_path,
            target_mb,
            requested_codec: config.video_codec.clone(),
            state: JobState::Queued,
            progress: 0.0,
            phase: "queued".into(),
            eta_seconds: None,
            speed_x: None,
            created_at: now_secs(),
            started_at: None,
            completed_at: None,
            original_size_bytes: orig_size,
            final_size_bytes: None,
            error: None,
            telemetry: None,
            logs: VecDeque::with_capacity(200),
            batch_id,
            cancel_flag: Arc::clone(&cancel_flag),
        };

        if let Ok(mut jobs) = self.jobs.write() {
            jobs.insert(task_id.clone(), record);
        }
        if let Ok(mut order) = self.job_order.write() {
            order.insert(0, task_id.clone());
        }
        self.notify_ui(EngineEvent::JobUpdated(task_id.clone()));

        let engine = Arc::clone(self);
        let tid = task_id.clone();
        self.runtime.spawn(async move {
            engine.run_job_task(tid, config, cancel_flag).await;
        });

        task_id
    }

    async fn run_job_task(
        self: Arc<Self>,
        task_id: String,
        config: CompressJobConfig,
        cancel_flag: Arc<AtomicBool>,
    ) {
        let permit = match self
            .gate
            .acquire(|| cancel_flag.load(Ordering::Relaxed))
            .await
        {
            Ok(p) => p,
            Err(CoreError::Canceled(msg)) => {
                self.mark_job_canceled(&task_id, Some(msg));
                return;
            }
            Err(e) => {
                self.mark_job_failed(&task_id, e.to_string());
                return;
            }
        };

        if let Ok(mut jobs) = self.jobs.write()
            && let Some(job) = jobs.get_mut(&task_id)
        {
            job.state = JobState::Running;
            job.phase = "probing".into();
            job.started_at = Some(now_secs());
        }
        self.notify_ui(EngineEvent::JobUpdated(task_id.clone()));

        let hw = self.hw_info();
        let emit_engine = Arc::clone(&self);
        let emit_tid = task_id.clone();
        let emit: Arc<dyn Fn(JobUpdate) + Send + Sync> = Arc::new(move |update| {
            emit_engine.apply_job_update(&emit_tid, update);
        });

        let result = run_compression_job(&task_id, config.clone(), &hw, cancel_flag, emit).await;
        drop(permit);

        match result {
            Ok(stats) => {
                self.mark_job_completed(&task_id, &stats, &config);
            }
            Err(CoreError::Canceled(msg)) => {
                self.mark_job_canceled(&task_id, Some(msg));
            }
            Err(e) => {
                self.mark_job_failed(&task_id, e.to_string());
            }
        }
    }

    fn apply_job_update(&self, task_id: &str, update: JobUpdate) {
        if let Ok(mut jobs) = self.jobs.write()
            && let Some(job) = jobs.get_mut(task_id)
        {
            match update {
                JobUpdate::Progress {
                    progress,
                    phase,
                    eta_seconds,
                    speed_x,
                } => {
                    job.progress = progress.clamp(0.0, 100.0);
                    job.phase = phase;
                    job.eta_seconds = eta_seconds;
                    job.speed_x = speed_x;
                }
                JobUpdate::Log(line) => {
                    if job.logs.len() >= 250 {
                        job.logs.pop_front();
                    }
                    job.logs.push_back(line);
                }
                JobUpdate::Telemetry(t) => {
                    job.telemetry = Some(t);
                }
                JobUpdate::Retry { message, .. } => {
                    if job.logs.len() >= 250 {
                        job.logs.pop_front();
                    }
                    job.logs.push_back(message);
                }
            }
        }
        self.notify_ui(EngineEvent::JobUpdated(task_id.to_string()));
    }

    fn mark_job_completed(
        &self,
        task_id: &str,
        stats: &JobResultStats,
        config: &CompressJobConfig,
    ) {
        let mut filename = String::new();
        if let Ok(mut jobs) = self.jobs.write()
            && let Some(job) = jobs.get_mut(task_id)
        {
            job.state = JobState::Completed;
            job.progress = 100.0;
            job.phase = "done".into();
            job.completed_at = Some(now_secs());
            job.final_size_bytes = Some(stats.final_size_bytes);
            job.output_path = stats.output_path.clone();
            job.telemetry = Some(stats.telemetry.clone());
            filename = job.filename.clone();
        }

        if self.settings().history_enabled {
            let orig_mb = stats.original_size_bytes as f64 / (1024.0 * 1024.0);
            let comp_mb = stats.final_size_bytes as f64 / (1024.0 * 1024.0);
            let reduction = if orig_mb > 0.0 {
                ((1.0 - comp_mb / orig_mb) * 1000.0).round() / 10.0
            } else {
                0.0
            };
            let entry = HistoryEntry {
                timestamp: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                filename,
                input_path: stats.input_path.to_string_lossy().into_owned(),
                output_path: stats.output_path.to_string_lossy().into_owned(),
                output_filename: stats
                    .output_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("output")
                    .to_string(),
                original_size_mb: (orig_mb * 100.0).round() / 100.0,
                compressed_size_mb: (comp_mb * 100.0).round() / 100.0,
                reduction_percent: reduction,
                video_codec: if config.audio_only {
                    "audio-only".into()
                } else {
                    stats.actual_encoder.clone()
                },
                audio_codec: stats.audio_codec.clone(),
                target_mb: (stats.target_mb * 100.0).round() / 100.0,
                preset: config.preset.as_str().into(),
                duration_seconds: (stats.elapsed_s * 10.0).round() / 10.0,
                task_id: task_id.to_string(),
                container: stats.container.clone(),
                tune: Some(config.tune.as_str().into()),
                audio_bitrate_kbps: Some(stats.audio_bitrate_kbps),
                max_width: stats.max_width,
                max_height: stats.max_height,
                start_time: config.start_time.clone(),
                end_time: config.end_time.clone(),
                encoder: Some(stats.actual_encoder.clone()),
            };
            if let Ok(updated) = self.history_store.append(entry) {
                if let Ok(mut guard) = self.history.write() {
                    *guard = updated;
                }
                self.notify_ui(EngineEvent::HistoryUpdated);
            }
        }

        self.notify_ui(EngineEvent::JobFinished(task_id.to_string()));
    }

    fn mark_job_canceled(&self, task_id: &str, message: Option<String>) {
        if let Ok(mut jobs) = self.jobs.write()
            && let Some(job) = jobs.get_mut(task_id)
        {
            job.state = JobState::Canceled;
            job.phase = "canceled".into();
            job.completed_at = Some(now_secs());
            job.error = None;
            if let Some(m) = message {
                job.logs.push_back(m);
            }
        }
        self.notify_ui(EngineEvent::JobFinished(task_id.to_string()));
    }

    fn mark_job_failed(&self, task_id: &str, error: String) {
        if let Ok(mut jobs) = self.jobs.write()
            && let Some(job) = jobs.get_mut(task_id)
        {
            job.state = JobState::Failed;
            job.phase = "done".into();
            job.completed_at = Some(now_secs());
            job.error = Some(error.clone());
            job.logs.push_back(format!("Error: {error}"));
        }
        self.notify_ui(EngineEvent::JobFinished(task_id.to_string()));
    }

    pub fn cancel_job(&self, task_id: &str) {
        if let Ok(jobs) = self.jobs.read()
            && let Some(job) = jobs.get(task_id)
        {
            job.cancel();
        }
    }

    pub fn cancel_all(&self) {
        if let Ok(jobs) = self.jobs.read() {
            for job in jobs.values() {
                if !job.state.is_terminal() {
                    job.cancel();
                }
            }
        }
    }

    pub fn clear_finished_jobs(&self) {
        let mut removed = Vec::new();
        if let Ok(mut jobs) = self.jobs.write() {
            jobs.retain(|id, job| {
                if job.state.is_terminal() {
                    removed.push(id.clone());
                    false
                } else {
                    true
                }
            });
        }
        if let Ok(mut order) = self.job_order.write() {
            order.retain(|id| !removed.contains(id));
        }
    }

    pub fn job_snapshot(&self, task_id: &str) -> Option<JobRecord> {
        self.jobs.read().ok()?.get(task_id).cloned()
    }

    pub fn jobs_snapshot(&self) -> Vec<JobRecord> {
        let order = self.job_order.read().map(|o| o.clone()).unwrap_or_default();
        let jobs = self.jobs.read();
        let Ok(jobs_map) = jobs else {
            return Vec::new();
        };
        order
            .iter()
            .filter_map(|id| jobs_map.get(id).cloned())
            .collect()
    }

    pub fn queue_counts(&self) -> (usize, usize, usize) {
        let Ok(jobs) = self.jobs.read() else {
            return (0, 0, 0);
        };
        let mut queued = 0;
        let mut running = 0;
        let mut completed = 0;
        for j in jobs.values() {
            match j.state {
                JobState::Queued => queued += 1,
                JobState::Running => running += 1,
                JobState::Completed => completed += 1,
                JobState::Failed | JobState::Canceled => {}
            }
        }
        (queued, running, completed)
    }

    pub fn shutdown(&self) {
        self.folder_watch.stop();
        self.cancel_all();
    }
}
