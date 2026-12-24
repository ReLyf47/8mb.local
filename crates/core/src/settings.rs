use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::constants::{
    AV1_AMF, AV1_MF, AV1_NVENC, AV1_QSV, AV1_VAAPI, H264_AMF, H264_MF, H264_NVENC, H264_QSV,
    H264_VAAPI, H264_VIDEOTOOLBOX, HEVC_AMF, HEVC_MF, HEVC_NVENC, HEVC_QSV, HEVC_VAAPI,
    HEVC_VIDEOTOOLBOX, LIBAOM_AV1, LIBX264, LIBX265, SVT_AV1,
};
use crate::error::{CoreError, CoreResult};

static SETTINGS_FILE_LOCK: Mutex<()> = Mutex::new(());

pub fn default_data_dir() -> PathBuf {
    if let Ok(explicit) = std::env::var("EIGHTMB_DATA_DIR") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Some(proj) = directories::ProjectDirs::from("local", "8mb", "8mblocal") {
        return proj.data_local_dir().to_path_buf();
    }
    std::env::temp_dir().join("8mblocal")
}

pub fn atomic_write_json<T: Serialize>(target: &Path, value: &T) -> CoreResult<()> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp_name = format!(
        ".{}.{}.tmp",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("data"),
        uuid::Uuid::new_v4().simple()
    );
    let tmp_path = target.with_file_name(tmp_name);
    let json = serde_json::to_string_pretty(value)?;
    {
        use std::io::Write;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp_path)?;
        file.write_all(json.as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
    }
    if let Err(err) = std::fs::rename(&tmp_path, target) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err.into());
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputMode {
    SameAsSource,
    CustomDir,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderWatchOutputMode {
    SameFolder,
    SpecificFolder,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OriginalBehavior {
    Keep,
    Move,
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExistingFilesPolicy {
    NewOnly,
    ProcessExisting,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderWatchConfig {
    pub enabled: bool,
    pub input_folder: String,
    pub profile: Option<String>,
    pub output_mode: FolderWatchOutputMode,
    pub output_folder: String,
    pub original_behavior: OriginalBehavior,
    pub existing_files: ExistingFilesPolicy,
    pub recursive: bool,
    pub stable_seconds: u64,
    pub poll_interval_seconds: u64,
    pub baseline_ts: f64,
}

impl Default for FolderWatchConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            input_folder: String::new(),
            profile: None,
            output_mode: FolderWatchOutputMode::SameFolder,
            output_folder: String::new(),
            original_behavior: OriginalBehavior::Keep,
            existing_files: ExistingFilesPolicy::NewOnly,
            recursive: false,
            stable_seconds: 5,
            poll_interval_seconds: 5,
            baseline_ts: 0.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PresetProfile {
    pub name: String,
    pub target_mb: f64,
    pub video_codec: String,
    pub audio_codec: String,
    pub preset: String,
    pub audio_kbps: u32,
    pub container: String,
    pub tune: String,
    #[serde(default)]
    pub max_output_fps: Option<f64>,
    #[serde(default)]
    pub auto_resolution: bool,
}

pub fn default_preset_profiles() -> Vec<PresetProfile> {
    vec![
        PresetProfile {
            name: "Discord 19.7 MB".into(),
            target_mb: 19.7,
            video_codec: H264_NVENC.into(),
            audio_codec: "libopus".into(),
            preset: "p3".into(),
            audio_kbps: 128,
            container: "mp4".into(),
            tune: "hq".into(),
            max_output_fps: None,
            auto_resolution: false,
        },
        PresetProfile {
            name: "Discord 8 MB".into(),
            target_mb: 8.0,
            video_codec: H264_NVENC.into(),
            audio_codec: "aac".into(),
            preset: "p3".into(),
            audio_kbps: 128,
            container: "mp4".into(),
            tune: "hq".into(),
            max_output_fps: None,
            auto_resolution: true,
        },
        PresetProfile {
            name: "AV1 9.7 MB (NVENC)".into(),
            target_mb: 9.7,
            video_codec: AV1_NVENC.into(),
            audio_codec: "libopus".into(),
            preset: "p5".into(),
            audio_kbps: 128,
            container: "mp4".into(),
            tune: "hq".into(),
            max_output_fps: None,
            auto_resolution: false,
        },
        PresetProfile {
            name: "HEVC 50 MB HQ".into(),
            target_mb: 50.0,
            video_codec: HEVC_NVENC.into(),
            audio_codec: "aac".into(),
            preset: "p6".into(),
            audio_kbps: 192,
            container: "mp4".into(),
            tune: "hq".into(),
            max_output_fps: None,
            auto_resolution: false,
        },
        PresetProfile {
            name: "Fast H.264 25 MB".into(),
            target_mb: 25.0,
            video_codec: H264_NVENC.into(),
            audio_codec: "aac".into(),
            preset: "p3".into(),
            audio_kbps: 128,
            container: "mp4".into(),
            tune: "ll".into(),
            max_output_fps: None,
            auto_resolution: false,
        },
        PresetProfile {
            name: "AV1 9.7 MB (SVT-AV1, CPU)".into(),
            target_mb: 9.7,
            video_codec: SVT_AV1.into(),
            audio_codec: "libopus".into(),
            preset: "p5".into(),
            audio_kbps: 128,
            container: "mkv".into(),
            tune: "hq".into(),
            max_output_fps: None,
            auto_resolution: false,
        },
    ]
}

pub fn default_codec_visibility() -> BTreeMap<String, bool> {
    let mut map = BTreeMap::new();
    for key in [
        H264_NVENC,
        HEVC_NVENC,
        AV1_NVENC,
        H264_QSV,
        HEVC_QSV,
        AV1_QSV,
        H264_VAAPI,
        HEVC_VAAPI,
        AV1_VAAPI,
        H264_AMF,
        HEVC_AMF,
        AV1_AMF,
        H264_MF,
        HEVC_MF,
        AV1_MF,
        H264_VIDEOTOOLBOX,
        HEVC_VIDEOTOOLBOX,
        LIBX264,
        LIBX265,
        SVT_AV1,
    ] {
        map.insert(key.to_string(), true);
    }
    map.insert("libaom_av1".to_string(), false);
    map.insert(LIBAOM_AV1.to_string(), false);
    map
}

pub fn default_size_buttons() -> Vec<f64> {
    vec![4.0, 5.0, 8.0, 9.7, 19.7, 50.0, 100.0]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub size_buttons: Vec<f64>,
    pub preset_profiles: Vec<PresetProfile>,
    pub default_preset: String,
    pub codec_visibility: BTreeMap<String, bool>,
    pub output_mode: OutputMode,
    pub custom_output_dir: String,
    pub worker_concurrency: String,
    pub history_enabled: bool,
    pub auto_open_folder_on_done: bool,
    pub folder_watch: FolderWatchConfig,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            size_buttons: default_size_buttons(),
            preset_profiles: default_preset_profiles(),
            default_preset: "Discord 19.7 MB".into(),
            codec_visibility: default_codec_visibility(),
            output_mode: OutputMode::SameAsSource,
            custom_output_dir: String::new(),
            worker_concurrency: "auto".into(),
            history_enabled: true,
            auto_open_folder_on_done: false,
            folder_watch: FolderWatchConfig::default(),
        }
    }
}

impl AppSettings {
    pub fn ensure_valid(&mut self) {
        if self.size_buttons.is_empty() {
            self.size_buttons = default_size_buttons();
        }
        if self.preset_profiles.is_empty() {
            self.preset_profiles = default_preset_profiles();
        }
        if !self
            .preset_profiles
            .iter()
            .any(|p| p.name == self.default_preset)
            && let Some(first) = self.preset_profiles.first()
        {
            self.default_preset = first.name.clone();
        }
        for (k, v) in default_codec_visibility() {
            self.codec_visibility.entry(k).or_insert(v);
        }
        // Keep at least one CPU encoder visible
        let any_cpu = [LIBX264, LIBX265, SVT_AV1]
            .iter()
            .any(|k| self.codec_visibility.get(*k).copied().unwrap_or(false));
        if !any_cpu {
            self.codec_visibility.insert(LIBX264.into(), true);
        }
        self.folder_watch.stable_seconds = self.folder_watch.stable_seconds.clamp(2, 60);
        self.folder_watch.poll_interval_seconds =
            self.folder_watch.poll_interval_seconds.clamp(2, 300);
    }

    pub fn validate_codec_visibility(vis: &BTreeMap<String, bool>) -> CoreResult<()> {
        let any_cpu = [LIBX264, LIBX265, SVT_AV1]
            .iter()
            .any(|k| vis.get(*k).copied().unwrap_or(false));
        if !any_cpu {
            return Err(CoreError::InvalidInput(
                "At least one CPU encoder (libx264, libx265, or libsvtav1) must remain enabled"
                    .into(),
            ));
        }
        Ok(())
    }

    pub fn load(data_dir: &Path) -> Self {
        let _guard = SETTINGS_FILE_LOCK.lock().ok();
        let path = data_dir.join("settings.json");
        let mut loaded = if path.is_file() {
            std::fs::read_to_string(&path)
                .ok()
                .and_then(|raw| serde_json::from_str::<AppSettings>(&raw).ok())
                .unwrap_or_default()
        } else {
            AppSettings::default()
        };
        loaded.ensure_valid();
        if !path.is_file() {
            let _ = atomic_write_json(&path, &loaded);
        }
        loaded
    }

    pub fn save(&mut self, data_dir: &Path) -> CoreResult<()> {
        self.ensure_valid();
        Self::validate_codec_visibility(&self.codec_visibility)?;
        let _guard = SETTINGS_FILE_LOCK.lock().ok();
        atomic_write_json(&data_dir.join("settings.json"), self)
    }

    pub fn default_profile(&self) -> PresetProfile {
        self.preset_profiles
            .iter()
            .find(|p| p.name == self.default_preset)
            .cloned()
            .or_else(|| self.preset_profiles.first().cloned())
            .unwrap_or_else(|| default_preset_profiles().remove(0))
    }

    pub fn is_codec_visible(&self, codec_id: &str) -> bool {
        self.codec_visibility.get(codec_id).copied().unwrap_or(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip_and_cpu_guard() {
        let tmp = std::env::temp_dir().join(format!("8mb_settings_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let mut s = AppSettings::load(&tmp);
        assert!(s.is_codec_visible(LIBX264));
        s.codec_visibility.insert(LIBX264.into(), false);
        s.codec_visibility.insert(LIBX265.into(), false);
        s.codec_visibility.insert(SVT_AV1.into(), false);
        s.ensure_valid();
        assert!(s.is_codec_visible(LIBX264));
        s.size_buttons = vec![8.0, 25.0];
        s.save(&tmp).unwrap();

        let reloaded = AppSettings::load(&tmp);
        assert_eq!(reloaded.size_buttons, vec![8.0, 25.0]);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
