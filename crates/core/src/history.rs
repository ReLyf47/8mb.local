use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::error::CoreResult;
use crate::settings::atomic_write_json;

static HISTORY_FILE_LOCK: Mutex<()> = Mutex::new(());
const MAX_HISTORY_ENTRIES: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub timestamp: String,
    pub filename: String,
    pub input_path: String,
    pub output_path: String,
    pub output_filename: String,
    pub original_size_mb: f64,
    pub compressed_size_mb: f64,
    pub reduction_percent: f64,
    pub video_codec: String,
    pub audio_codec: String,
    pub target_mb: f64,
    pub preset: String,
    pub duration_seconds: f64,
    pub task_id: String,
    pub container: String,
    #[serde(default)]
    pub tune: Option<String>,
    #[serde(default)]
    pub audio_bitrate_kbps: Option<u32>,
    #[serde(default)]
    pub max_width: Option<u32>,
    #[serde(default)]
    pub max_height: Option<u32>,
    #[serde(default)]
    pub start_time: Option<String>,
    #[serde(default)]
    pub end_time: Option<String>,
    #[serde(default)]
    pub encoder: Option<String>,
}

#[derive(Debug, Clone)]
pub struct HistoryStore {
    path: PathBuf,
}

impl HistoryStore {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            path: data_dir.join("history.json"),
        }
    }

    pub fn load(&self) -> Vec<HistoryEntry> {
        let _guard = HISTORY_FILE_LOCK.lock().ok();
        if !self.path.is_file() {
            return Vec::new();
        }
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|s| serde_json::from_str::<Vec<HistoryEntry>>(&s).ok())
            .unwrap_or_default()
    }

    pub fn append(&self, mut entry: HistoryEntry) -> CoreResult<Vec<HistoryEntry>> {
        if entry.timestamp.is_empty() {
            entry.timestamp = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        }
        let _guard = HISTORY_FILE_LOCK.lock().ok();
        let mut entries = if self.path.is_file() {
            std::fs::read_to_string(&self.path)
                .ok()
                .and_then(|s| serde_json::from_str::<Vec<HistoryEntry>>(&s).ok())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        entries.insert(0, entry);
        if entries.len() > MAX_HISTORY_ENTRIES {
            entries.truncate(MAX_HISTORY_ENTRIES);
        }
        atomic_write_json(&self.path, &entries)?;
        Ok(entries)
    }

    pub fn delete(&self, task_id: &str) -> CoreResult<Vec<HistoryEntry>> {
        let _guard = HISTORY_FILE_LOCK.lock().ok();
        let mut entries = if self.path.is_file() {
            std::fs::read_to_string(&self.path)
                .ok()
                .and_then(|s| serde_json::from_str::<Vec<HistoryEntry>>(&s).ok())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        entries.retain(|e| e.task_id != task_id);
        atomic_write_json(&self.path, &entries)?;
        Ok(entries)
    }

    pub fn clear(&self) -> CoreResult<()> {
        let _guard = HISTORY_FILE_LOCK.lock().ok();
        let empty: Vec<HistoryEntry> = Vec::new();
        atomic_write_json(&self.path, &empty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_append_delete_clear() {
        let tmp = std::env::temp_dir().join(format!("8mb_hist_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let store = HistoryStore::new(&tmp);
        let entry = HistoryEntry {
            timestamp: String::new(),
            filename: "clip.mp4".into(),
            input_path: "/tmp/clip.mp4".into(),
            output_path: "/tmp/clip_8mblocal_12345678.mp4".into(),
            output_filename: "clip_8mblocal_12345678.mp4".into(),
            original_size_mb: 50.0,
            compressed_size_mb: 7.8,
            reduction_percent: 84.4,
            video_codec: "av1_nvenc".into(),
            audio_codec: "aac".into(),
            target_mb: 8.0,
            preset: "p3".into(),
            duration_seconds: 2.1,
            task_id: "t1".into(),
            container: "mp4".into(),
            tune: Some("hq".into()),
            audio_bitrate_kbps: Some(128),
            max_width: None,
            max_height: None,
            start_time: None,
            end_time: None,
            encoder: Some("av1_nvenc".into()),
        };
        let list = store.append(entry).unwrap();
        assert_eq!(list.len(), 1);
        let list = store.delete("t1").unwrap();
        assert!(list.is_empty());
        store.clear().unwrap();
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
