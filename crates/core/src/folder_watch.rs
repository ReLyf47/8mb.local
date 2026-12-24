use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;

use crate::constants::is_video_path;
use crate::engine::CompressionEngine;
use crate::pipeline::{
    AudioCodec, CompressJobConfig, ContainerFormat, NvencTune, PresetSpeed, ResolutionMode,
    TargetMode,
};
use crate::probe::ffprobe_info;
use crate::settings::{
    ExistingFilesPolicy, FolderWatchConfig, FolderWatchOutputMode, OriginalBehavior,
    atomic_write_json,
};

const IGNORED_SUFFIXES: &[&str] = &["part", "partial", "tmp", "crdownload", "download"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchRecord {
    pub task_id: String,
    pub input_path: String,
    pub output_path: String,
    pub size: u64,
    pub mtime_ns: u128,
    pub status: String,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FolderWatchStatus {
    pub running: bool,
    pub last_scan_epoch: Option<u64>,
    pub last_error: Option<String>,
    pub queued_count: usize,
    pub queued_total: usize,
}

fn canonical_key(path: &Path) -> String {
    std::fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

fn unique_destination(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
    for idx in 1..1000 {
        let name = if ext.is_empty() {
            format!("{stem}_{idx}")
        } else {
            format!("{stem}_{idx}.{ext}")
        };
        let cand = path.with_file_name(name);
        if !cand.exists() {
            return cand;
        }
    }
    path.with_file_name(format!("{stem}_{}.{}", uuid::Uuid::new_v4().simple(), ext))
}

fn mtime_ns_of(meta: &std::fs::Metadata) -> u128 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

fn mtime_secs_of(meta: &std::fs::Metadata) -> f64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn candidate_files(root: &Path, recursive: bool) -> Vec<(PathBuf, std::fs::Metadata)> {
    let mut stack = vec![root.to_path_buf()];
    let mut results = Vec::new();
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                if recursive {
                    let is_processed = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.eq_ignore_ascii_case("processed"));
                    if !is_processed {
                        stack.push(path);
                    }
                }
                continue;
            }
            if !meta.is_file() || !is_video_path(&path) {
                continue;
            }
            let ext_ignored = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| IGNORED_SUFFIXES.contains(&e.to_ascii_lowercase().as_str()));
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if ext_ignored || name.contains("_8mblocal_") {
                continue;
            }
            results.push((path, meta));
        }
    }
    results.sort_by_key(|(p, _)| canonical_key(p));
    results
}

pub struct FolderWatchService {
    state_path: PathBuf,
    status: Arc<RwLock<FolderWatchStatus>>,
    task_handle: Mutex<Option<JoinHandle<()>>>,
}

impl FolderWatchService {
    pub fn new(data_dir: &Path) -> Arc<Self> {
        Arc::new(Self {
            state_path: data_dir.join("folder_watch_state.json"),
            status: Arc::new(RwLock::new(FolderWatchStatus::default())),
            task_handle: Mutex::new(None),
        })
    }

    pub fn status(&self) -> FolderWatchStatus {
        self.status.read().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn stop(&self) {
        if let Ok(mut guard) = self.task_handle.lock()
            && let Some(h) = guard.take()
        {
            h.abort();
        }
        if let Ok(mut st) = self.status.write() {
            st.running = false;
        }
    }

    pub fn reload(self: &Arc<Self>, engine: Arc<CompressionEngine>, config: FolderWatchConfig) {
        self.stop();
        if !config.enabled || config.input_folder.trim().is_empty() {
            if let Ok(mut st) = self.status.write() {
                st.running = false;
                st.last_error = None;
            }
            return;
        }
        let svc = Arc::clone(self);
        if let Ok(mut st) = self.status.write() {
            st.running = true;
            st.last_error = None;
        }
        let eng = Arc::clone(&engine);
        let handle = engine.spawn(async move {
            svc.run_loop(eng, config).await;
        });
        if let Ok(mut guard) = self.task_handle.lock() {
            *guard = Some(handle);
        }
    }

    fn load_state(&self) -> BTreeMap<String, WatchRecord> {
        if !self.state_path.is_file() {
            return BTreeMap::new();
        }
        std::fs::read_to_string(&self.state_path)
            .ok()
            .and_then(|s| serde_json::from_str::<BTreeMap<String, WatchRecord>>(&s).ok())
            .unwrap_or_default()
    }

    fn save_record(&self, key: String, record: WatchRecord) {
        let mut map = self.load_state();
        map.insert(key, record);
        let _ = atomic_write_json(&self.state_path, &map);
    }

    async fn run_loop(self: Arc<Self>, engine: Arc<CompressionEngine>, config: FolderWatchConfig) {
        let mut pending: HashMap<String, WatchRecord> = HashMap::new();
        let mut pending_paths: HashSet<String> = HashSet::new();
        let mut stable: HashMap<String, (u64, u128, Instant)> = HashMap::new();

        // Rehydrate any queued/running jobs from state
        for record in self.load_state().into_values() {
            if matches!(record.status.as_str(), "queued" | "running") {
                pending_paths.insert(canonical_key(Path::new(&record.input_path)));
                pending.insert(record.task_id.clone(), record);
            }
        }

        let poll_dur = Duration::from_secs(config.poll_interval_seconds.clamp(2, 300));
        loop {
            // 1) Reconcile pending
            let pending_ids: Vec<String> = pending.keys().cloned().collect();
            for task_id in pending_ids {
                let Some(job) = engine.job_snapshot(&task_id) else {
                    continue;
                };
                if !job.state.is_terminal() {
                    continue;
                }
                if let Some(mut rec) = pending.remove(&task_id) {
                    let key = canonical_key(Path::new(&rec.input_path));
                    pending_paths.remove(&key);
                    if job.state == crate::engine::JobState::Completed {
                        let out_p = PathBuf::from(&rec.output_path);
                        let valid = tokio::task::spawn_blocking({
                            let p = out_p.clone();
                            move || {
                                p.is_file()
                                    && std::fs::metadata(&p).map(|m| m.len() > 0).unwrap_or(false)
                                    && ffprobe_info(&p, false).is_ok()
                            }
                        })
                        .await
                        .unwrap_or(false);
                        if valid {
                            let src = PathBuf::from(&rec.input_path);
                            match config.original_behavior {
                                OriginalBehavior::Keep => {}
                                OriginalBehavior::Delete => {
                                    let _ = std::fs::remove_file(&src);
                                }
                                OriginalBehavior::Move => {
                                    if src.exists()
                                        && let Some(out_parent) = out_p.parent()
                                    {
                                        let proc_dir = out_parent.join("processed");
                                        let _ = std::fs::create_dir_all(&proc_dir);
                                        let dest = unique_destination(
                                            &proc_dir.join(src.file_name().unwrap_or_default()),
                                        );
                                        let _ = std::fs::rename(&src, dest);
                                    }
                                }
                            }
                            rec.status = "succeeded".into();
                        } else {
                            rec.status = "failed".into();
                            rec.error = Some("Output validation failed".into());
                        }
                    } else {
                        rec.status = "failed".into();
                        rec.error = job.error.clone();
                    }
                    self.save_record(key, rec);
                }
            }

            // 2) Scan input folder
            let root = PathBuf::from(config.input_folder.trim());
            if !root.is_dir() {
                if let Ok(mut st) = self.status.write() {
                    st.last_error = Some(format!("Input folder unavailable: {}", root.display()));
                    st.queued_count = pending.len();
                }
                tokio::time::sleep(poll_dur).await;
                continue;
            }

            let recursive = config.recursive;
            let files = tokio::task::spawn_blocking(move || candidate_files(&root, recursive))
                .await
                .unwrap_or_default();
            let now_epoch = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            if let Ok(mut st) = self.status.write() {
                st.last_scan_epoch = Some(now_epoch);
                st.last_error = None;
                st.queued_count = pending.len();
            }

            let present_keys: HashSet<String> =
                files.iter().map(|(p, _)| canonical_key(p)).collect();
            stable.retain(|k, _| present_keys.contains(k));

            let state_map = self.load_state();
            let mut queued_this_scan = 0;

            for (path, meta) in files {
                if queued_this_scan >= 10 {
                    break;
                }
                if config.existing_files == ExistingFilesPolicy::NewOnly
                    && mtime_secs_of(&meta) <= config.baseline_ts
                {
                    continue;
                }
                let key = canonical_key(&path);
                let size = meta.len();
                let mtime_ns = mtime_ns_of(&meta);
                let entry = stable.get(&key).copied();
                match entry {
                    Some((prev_size, prev_mt, since))
                        if prev_size == size && prev_mt == mtime_ns =>
                    {
                        if since.elapsed().as_secs() < config.stable_seconds.clamp(2, 60) {
                            continue;
                        }
                    }
                    _ => {
                        stable.insert(key, (size, mtime_ns, Instant::now()));
                        continue;
                    }
                }
                if pending_paths.contains(&key) {
                    continue;
                }
                if let Some(saved) = state_map.get(&key)
                    && saved.size == size
                    && saved.mtime_ns == mtime_ns
                    && matches!(
                        saved.status.as_str(),
                        "queued" | "running" | "succeeded" | "failed"
                    )
                {
                    continue;
                }

                // Probe before queuing
                let probe_res = tokio::task::spawn_blocking({
                    let p = path.clone();
                    move || ffprobe_info(&p, false)
                })
                .await
                .ok()
                .and_then(|r| r.ok());
                if probe_res.is_none() {
                    continue;
                }

                let settings = engine.settings();
                let profile = config
                    .profile
                    .as_deref()
                    .and_then(|name| {
                        settings
                            .preset_profiles
                            .iter()
                            .find(|p| p.name == name)
                            .cloned()
                    })
                    .unwrap_or_else(|| settings.default_profile());

                let out_dir = match config.output_mode {
                    FolderWatchOutputMode::SameFolder => {
                        path.parent().unwrap_or(Path::new(".")).to_path_buf()
                    }
                    FolderWatchOutputMode::SpecificFolder => {
                        PathBuf::from(config.output_folder.trim())
                    }
                };
                let _ = std::fs::create_dir_all(&out_dir);

                let job_cfg = CompressJobConfig {
                    input_path: path.clone(),
                    output_path: None,
                    output_dir: Some(out_dir),
                    target: TargetMode::SizeMb(profile.target_mb),
                    video_codec: profile.video_codec.clone(),
                    audio_codec: AudioCodec::from_str_lossy(&profile.audio_codec),
                    audio_bitrate_kbps: profile.audio_kbps,
                    preset: PresetSpeed::from_str_lossy(&profile.preset),
                    tune: NvencTune::from_str_lossy(&profile.tune),
                    container: ContainerFormat::from_str_lossy(&profile.container),
                    resolution: if profile.auto_resolution {
                        ResolutionMode::Auto { min_height: 240 }
                    } else {
                        ResolutionMode::Original
                    },
                    max_output_fps: profile.max_output_fps,
                    start_time: None,
                    end_time: None,
                    prefer_hw_decode: true,
                    fast_mp4_finalize: false,
                    audio_only: false,
                };

                let task_id = engine.submit_job(job_cfg);
                if let Some(job) = engine.job_snapshot(&task_id) {
                    let rec = WatchRecord {
                        task_id: task_id.clone(),
                        input_path: path.to_string_lossy().into_owned(),
                        output_path: job.output_path.to_string_lossy().into_owned(),
                        size,
                        mtime_ns,
                        status: "queued".into(),
                        error: None,
                    };
                    self.save_record(key.clone(), rec.clone());
                    pending.insert(task_id, rec);
                    pending_paths.insert(key);
                    queued_this_scan += 1;
                    if let Ok(mut st) = self.status.write() {
                        st.queued_total += 1;
                        st.queued_count = pending.len();
                    }
                }
            }

            tokio::time::sleep(poll_dur).await;
        }
    }
}
