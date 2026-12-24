use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};

use crate::auto_res::choose_auto_resolution;
use crate::auto_res::scaled_even_dimensions;
use crate::bitrate::{
    build_trim_options, calc_bitrates, compute_cpu_threads, compute_effective_audio_budget,
    compute_gop_size, compute_initial_vbv_and_safety, compute_retry_vbv_multipliers,
    container_mux_overhead, effective_trim_duration,
};
use crate::constants::{
    AMF_ENCODERS, LIBAOM_AV1, LIBX264, LIBX265, MAX_RETRY_COUNT, MF_ENCODERS, QSV_ENCODERS,
    SVT_AV1, VAAPI_ENCODERS, VIDEOTOOLBOX_ENCODERS, cpu_fallback_for, encoder_display_label,
    ffmpeg_input_security_args, is_cpu_encoder, is_hw_encoder,
};
use crate::error::{CoreError, CoreResult};
use crate::hw::{HwInfo, get_ffmpeg_inventory, gpu_env, map_codec_to_hw};
use crate::metadata::{
    COLOR_METADATA_OPTIONS, ffmpeg_rejected_color_metadata, hardware_input_pixel_format,
    hardware_profile_flags, is_hdr_metadata, qsv_hardware_decode_supported, qsv_input_filter,
    qsv_vpp_filter, remove_option_pairs, source_color_metadata_args, source_is_10bit,
    vaapi_input_filter,
};
use crate::probe::{MediaInfo, ffprobe_info};
use crate::process::{
    configure_std_command, configure_tokio_process_group, ffmpeg_bin, kill_tokio_child_tree,
};
use crate::progress::{
    friendly_ffmpeg_error_hint, parse_ffmpeg_out_time, parse_ffmpeg_speed, update_speed_ewma,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum TargetMode {
    SizeMb(f64),
    VideoBitrateKbps(f64),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum ResolutionMode {
    Original,
    Auto {
        min_height: u32,
    },
    Height(u32),
    Custom {
        max_width: Option<u32>,
        max_height: Option<u32>,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AudioCodec {
    LibOpus,
    Aac,
    None,
}

impl AudioCodec {
    pub fn as_ffmpeg_str(self) -> Option<&'static str> {
        match self {
            Self::LibOpus => Some("libopus"),
            Self::Aac => Some("aac"),
            Self::None => None,
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "aac" => Self::Aac,
            "none" | "mute" => Self::None,
            _ => Self::LibOpus,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::LibOpus => "Opus (libopus)",
            Self::Aac => "AAC",
            Self::None => "No Audio (Mute)",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ContainerFormat {
    Mp4,
    Mkv,
}

impl ContainerFormat {
    pub fn ext(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mkv => "mkv",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        if s.trim().eq_ignore_ascii_case("mkv") {
            Self::Mkv
        } else {
            Self::Mp4
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PresetSpeed {
    P1,
    P2,
    P3,
    P4,
    P5,
    P6,
    P7,
    ExtraQuality,
}

impl PresetSpeed {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::P1 => "p1",
            Self::P2 => "p2",
            Self::P3 => "p3",
            Self::P4 => "p4",
            Self::P5 => "p5",
            Self::P6 => "p6",
            Self::P7 => "p7",
            Self::ExtraQuality => "extraquality",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::P1 => "Fastest (P1)",
            Self::P2 => "Very Fast (P2)",
            Self::P3 => "Fast (P3)",
            Self::P4 => "Balanced (P4)",
            Self::P5 => "Quality (P5)",
            Self::P6 => "Slow / High (P6)",
            Self::P7 => "Slowest (P7)",
            Self::ExtraQuality => "Extra Quality",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "p1" | "ultrafast" => Self::P1,
            "p2" | "superfast" => Self::P2,
            "p3" | "veryfast" => Self::P3,
            "p4" | "faster" | "medium" => Self::P4,
            "p5" | "fast" => Self::P5,
            "p6" | "slow" => Self::P6,
            "p7" | "slower" | "veryslow" => Self::P7,
            "extraquality" => Self::ExtraQuality,
            _ => Self::P3,
        }
    }

    pub const ALL: &'static [Self] = &[
        Self::P1,
        Self::P2,
        Self::P3,
        Self::P4,
        Self::P5,
        Self::P6,
        Self::P7,
        Self::ExtraQuality,
    ];
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NvencTune {
    Hq,
    Ll,
    Ull,
    Lossless,
}

impl NvencTune {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hq => "hq",
            Self::Ll => "ll",
            Self::Ull => "ull",
            Self::Lossless => "lossless",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Hq => "High Quality (hq)",
            Self::Ll => "Low Latency (ll)",
            Self::Ull => "Ultra Low Latency (ull)",
            Self::Lossless => "Lossless",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "ll" => Self::Ll,
            "ull" => Self::Ull,
            "lossless" => Self::Lossless,
            _ => Self::Hq,
        }
    }

    pub const ALL: &'static [Self] = &[Self::Hq, Self::Ll, Self::Ull, Self::Lossless];
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompressJobConfig {
    pub input_path: PathBuf,
    pub output_path: Option<PathBuf>,
    pub output_dir: Option<PathBuf>,
    pub target: TargetMode,
    pub video_codec: String,
    pub audio_codec: AudioCodec,
    pub audio_bitrate_kbps: u32,
    pub preset: PresetSpeed,
    pub tune: NvencTune,
    pub container: ContainerFormat,
    pub resolution: ResolutionMode,
    pub max_output_fps: Option<f64>,
    pub start_time: Option<String>,
    pub end_time: Option<String>,
    pub prefer_hw_decode: bool,
    pub fast_mp4_finalize: bool,
    pub audio_only: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DecoderInfo {
    pub name: String,
    pub hardware_used: bool,
    pub hardware_type: Option<String>,
    pub device: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct JobTelemetry {
    pub requested_encoder: String,
    pub resolved_encoder: String,
    pub actual_encoder: Option<String>,
    pub hardware_used: Option<bool>,
    pub hardware_type: String,
    pub render_device: Option<String>,
    pub fallback_occurred: bool,
    pub fallback_stage: String,
    pub fallback_reason: Option<String>,
    pub decoder: DecoderInfo,
}

#[derive(Debug, Clone)]
pub enum JobUpdate {
    Progress {
        progress: f32,
        phase: String,
        eta_seconds: Option<f64>,
        speed_x: Option<f64>,
    },
    Log(String),
    Telemetry(JobTelemetry),
    Retry {
        attempt: usize,
        max_attempts: usize,
        overage_percent: f64,
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobResultStats {
    pub input_path: PathBuf,
    pub output_path: PathBuf,
    pub original_size_bytes: u64,
    pub final_size_bytes: u64,
    pub duration_s: f64,
    pub elapsed_s: f64,
    pub target_mb: f64,
    pub actual_encoder: String,
    pub audio_codec: String,
    pub audio_bitrate_kbps: u32,
    pub container: String,
    pub max_width: Option<u32>,
    pub max_height: Option<u32>,
    pub telemetry: JobTelemetry,
}

pub fn resolve_output_path(
    input_path: &Path,
    output_dir_override: Option<&Path>,
    task_id: &str,
    container: ContainerFormat,
    audio_only: bool,
) -> PathBuf {
    let ext = if audio_only { "m4a" } else { container.ext() };
    let stem = input_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("video");
    let short_id = &task_id[..task_id.len().min(8)];
    let dir = output_dir_override
        .or_else(|| input_path.parent())
        .unwrap_or_else(|| Path::new("."));
    let base_name = format!("{stem}_8mblocal_{short_id}.{ext}");
    let mut candidate = dir.join(base_name);
    if !candidate.exists() {
        return candidate;
    }
    for idx in 2..1000 {
        let alt = format!("{stem}_8mblocal_{short_id}_{idx}.{ext}");
        candidate = dir.join(alt);
        if !candidate.exists() {
            return candidate;
        }
    }
    candidate
}

pub fn cpu_filter_chain(filters: &[String]) -> Vec<String> {
    let mut converted = Vec::new();
    for entry in filters {
        for item in entry.split(',') {
            let trimmed = item.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(rest) = trimmed
                .strip_prefix("scale_npp=")
                .or_else(|| trimmed.strip_prefix("scale_cuda="))
                .or_else(|| trimmed.strip_prefix("vpp_qsv="))
            {
                converted.push(format!("scale={rest}"));
                continue;
            }
            if trimmed == "hwdownload" || trimmed.starts_with("hwupload") {
                continue;
            }
            if trimmed.starts_with("format=")
                && (trimmed.contains("vaapi")
                    || matches!(trimmed, "format=nv12" | "format=p010" | "format=p010le"))
            {
                continue;
            }
            converted.push(trimmed.to_string());
        }
    }
    if converted.is_empty() {
        Vec::new()
    } else {
        vec![converted.join(",")]
    }
}

pub fn replace_bitrate_args(
    command: &[String],
    video_kbps: u32,
    maxrate_mult: f64,
    bufsize_mult: f64,
    strip_cq: bool,
) -> Vec<String> {
    let vb = video_kbps.max(48);
    let maxrate = ((vb as f64) * maxrate_mult) as u32;
    let bufsize = ((vb as f64) * bufsize_mult) as u32;

    let mut updated = Vec::with_capacity(command.len());
    let mut i = 0;
    while i < command.len() {
        let tok = &command[i];
        if strip_cq && matches!(tok.as_str(), "-crf" | "-cq" | "-cq:v") && i + 1 < command.len() {
            i += 2;
            continue;
        }
        if i + 1 < command.len() {
            match tok.as_str() {
                "-b:v" => {
                    updated.push(tok.clone());
                    updated.push(format!("{vb}k"));
                    i += 2;
                    continue;
                }
                "-maxrate" => {
                    updated.push(tok.clone());
                    updated.push(format!("{maxrate}k"));
                    i += 2;
                    continue;
                }
                "-bufsize" => {
                    updated.push(tok.clone());
                    updated.push(format!("{bufsize}k"));
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }
        updated.push(tok.clone());
        i += 1;
    }
    updated
}

pub fn build_encoder_preset_and_rc_flags(
    actual_encoder: &str,
    preset: PresetSpeed,
    tune: NvencTune,
    bitrate_mode: bool,
    fps: Option<f64>,
    cpu_threads: usize,
) -> (Vec<String>, Vec<String>, bool) {
    let gop_str = compute_gop_size(fps).to_string();
    let gop = ["-g", gop_str.as_str()];
    let mut preset_flags: Vec<String> = Vec::new();
    let mut tune_flags: Vec<String> = Vec::new();
    let mut use_two_pass = false;

    if actual_encoder.ends_with("_nvenc") {
        if preset == PresetSpeed::ExtraQuality && !bitrate_mode {
            preset_flags = [
                "-preset",
                "p7",
                "-rc",
                "vbr",
                "-multipass",
                "fullres",
                "-rc-lookahead",
                "32",
                "-spatial-aq",
                "1",
                "-temporal-aq",
                "1",
                "-aq-strength",
                "8",
            ]
            .into_iter()
            .chain(gop)
            .map(str::to_string)
            .collect();
            tune_flags = vec!["-tune".into(), "hq".into()];
        } else {
            let eff_p = if preset == PresetSpeed::ExtraQuality && bitrate_mode {
                PresetSpeed::P6
            } else {
                preset
            };
            let p_str = eff_p.as_str();
            match eff_p {
                PresetSpeed::P6 | PresetSpeed::P7 => {
                    preset_flags = [
                        "-preset",
                        p_str,
                        "-rc",
                        "vbr",
                        "-multipass",
                        "fullres",
                        "-rc-lookahead",
                        "32",
                        "-spatial-aq",
                        "1",
                        "-temporal-aq",
                        "1",
                        "-aq-strength",
                        "8",
                    ]
                    .into_iter()
                    .chain(gop)
                    .map(str::to_string)
                    .collect();
                }
                PresetSpeed::P5 => {
                    preset_flags = [
                        "-preset",
                        p_str,
                        "-rc",
                        "vbr",
                        "-multipass",
                        "qres",
                        "-rc-lookahead",
                        "16",
                        "-spatial-aq",
                        "1",
                        "-temporal-aq",
                        "1",
                        "-aq-strength",
                        "8",
                    ]
                    .into_iter()
                    .chain(gop)
                    .map(str::to_string)
                    .collect();
                }
                PresetSpeed::P3 | PresetSpeed::P4 => {
                    preset_flags = [
                        "-preset",
                        p_str,
                        "-rc",
                        "vbr",
                        "-multipass",
                        "disabled",
                        "-spatial-aq",
                        "1",
                    ]
                    .into_iter()
                    .chain(gop)
                    .map(str::to_string)
                    .collect();
                }
                _ => {
                    preset_flags = ["-preset", p_str, "-rc", "vbr", "-multipass", "disabled"]
                        .into_iter()
                        .chain(gop)
                        .map(str::to_string)
                        .collect();
                }
            }
            tune_flags = vec!["-tune".into(), tune.as_str().into()];
        }
    } else if QSV_ENCODERS.contains(&actual_encoder) {
        let qsv_preset = if preset == PresetSpeed::ExtraQuality && !bitrate_mode {
            "slow"
        } else {
            match preset {
                PresetSpeed::P1 => "veryfast",
                PresetSpeed::P2 => "faster",
                PresetSpeed::P3 => "fast",
                PresetSpeed::P4 => "medium",
                PresetSpeed::P5 => "slow",
                PresetSpeed::P6 => "slower",
                PresetSpeed::P7 => "veryslow",
                PresetSpeed::ExtraQuality => "medium",
            }
        };
        preset_flags.push("-preset".into());
        preset_flags.push(qsv_preset.into());
        if matches!(
            preset,
            PresetSpeed::P5 | PresetSpeed::P6 | PresetSpeed::P7 | PresetSpeed::ExtraQuality
        ) {
            preset_flags.push("-extbrc".into());
            preset_flags.push("1".into());
        }
        preset_flags.extend(gop.iter().map(|s| (*s).into()));
    } else if VAAPI_ENCODERS.contains(&actual_encoder) {
        preset_flags.extend(["-rc_mode", "VBR"].into_iter().map(str::to_string));
        preset_flags.extend(gop.iter().map(|s| (*s).into()));
    } else if AMF_ENCODERS.contains(&actual_encoder) {
        let qual = match preset {
            PresetSpeed::P1 | PresetSpeed::P2 => "speed",
            PresetSpeed::P3 | PresetSpeed::P4 => "balanced",
            _ => "quality",
        };
        preset_flags.extend(
            ["-quality", qual, "-rc", "vbr_peak", "-vbaq", "1"]
                .into_iter()
                .map(str::to_string),
        );
        preset_flags.extend(gop.iter().map(|s| (*s).into()));
    } else if MF_ENCODERS.contains(&actual_encoder)
        || VIDEOTOOLBOX_ENCODERS.contains(&actual_encoder)
    {
        preset_flags.extend(gop.iter().map(|s| (*s).into()));
    } else if actual_encoder == LIBX264 || actual_encoder == LIBX265 {
        let cpu_preset = if preset == PresetSpeed::ExtraQuality && !bitrate_mode {
            "slower"
        } else {
            match preset {
                PresetSpeed::P1 => "ultrafast",
                PresetSpeed::P2 => "superfast",
                PresetSpeed::P3 => "veryfast",
                PresetSpeed::P4 => "faster",
                PresetSpeed::P5 => "fast",
                PresetSpeed::P6 => "medium",
                PresetSpeed::P7 | PresetSpeed::ExtraQuality => "slow",
            }
        };
        let thr_str = cpu_threads.to_string();
        preset_flags.extend(
            ["-preset", cpu_preset, "-threads", thr_str.as_str()]
                .into_iter()
                .map(str::to_string),
        );
        preset_flags.extend(gop.iter().map(|s| (*s).into()));
        if actual_encoder == LIBX264 {
            tune_flags = vec!["-tune".into(), "film".into()];
        }
        use_two_pass = !bitrate_mode;
    } else if actual_encoder == SVT_AV1 {
        let svt_preset = if preset == PresetSpeed::ExtraQuality && !bitrate_mode {
            "4"
        } else {
            match preset {
                PresetSpeed::P1 => "12",
                PresetSpeed::P2 => "10",
                PresetSpeed::P3 => "9",
                PresetSpeed::P4 => "8",
                PresetSpeed::P5 => "7",
                PresetSpeed::P6 => "6",
                PresetSpeed::P7 | PresetSpeed::ExtraQuality => "4",
            }
        };
        let thr_str = cpu_threads.to_string();
        preset_flags.extend(
            ["-preset", svt_preset, "-threads", thr_str.as_str()]
                .into_iter()
                .map(str::to_string),
        );
        preset_flags.extend(gop.iter().map(|s| (*s).into()));
        if let Ok(lp) = std::env::var("SVTAV1_LP") {
            let trimmed = lp.trim();
            if let Ok(val) = trimmed.parse::<u32>() {
                let clamped = val.min(6);
                preset_flags.push("-svtav1-params".into());
                preset_flags.push(format!("lp={clamped}"));
            }
        }
    } else if actual_encoder == LIBAOM_AV1 {
        let cpu_used = if preset == PresetSpeed::ExtraQuality && !bitrate_mode {
            "0"
        } else {
            match preset {
                PresetSpeed::P1 => "8",
                PresetSpeed::P2 => "7",
                PresetSpeed::P3 => "6",
                PresetSpeed::P4 => "5",
                PresetSpeed::P5 | PresetSpeed::P6 => "4",
                PresetSpeed::P7 | PresetSpeed::ExtraQuality => "2",
            }
        };
        preset_flags.extend(
            ["-cpu-used", cpu_used, "-row-mt", "1"]
                .into_iter()
                .map(str::to_string),
        );
        preset_flags.extend(gop.iter().map(|s| (*s).into()));
    }

    (preset_flags, tune_flags, use_two_pass)
}

fn mp4_video_tag_args(output_path: &Path, encoder: &str) -> Vec<String> {
    let is_mp4 = output_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("mp4"));
    if is_mp4 && (encoder == LIBX265 || encoder.to_ascii_lowercase().contains("hevc")) {
        vec!["-tag:v".into(), "hvc1".into()]
    } else {
        Vec::new()
    }
}

fn cuda_decode_allowed(in_codec: Option<&str>, pix_fmt: Option<&str>, rot_deg: i32) -> bool {
    if rot_deg.rem_euclid(360) != 0 {
        return false;
    }
    let pf = pix_fmt.unwrap_or("").trim().to_ascii_lowercase();
    match in_codec.unwrap_or("") {
        "h264" => matches!(pf.as_str(), "yuv420p" | "yuvj420p" | "nv12"),
        "hevc" => matches!(
            pf.as_str(),
            "yuv420p" | "yuvj420p" | "nv12" | "yuv420p10le" | "p010le"
        ),
        _ => false,
    }
}

fn resolve_cuda_scale_filter(filters_inventory: &str) -> Option<&'static str> {
    if filters_inventory.contains("scale_cuda") {
        Some("scale_cuda")
    } else if filters_inventory.contains("scale_npp") {
        Some("scale_npp")
    } else {
        None
    }
}

fn apply_cuda_scale_filter(
    filters: &[String],
    cuda_scale_name: Option<&str>,
    force_nv12: bool,
    preserve_10bit_hdr: bool,
    non_square_sar: bool,
) -> (Vec<String>, bool) {
    if filters.is_empty() && !force_nv12 {
        return (Vec::new(), true);
    }
    match cuda_scale_name {
        Some("scale_cuda") => {
            let mut updated = Vec::new();
            let mut saw_scale = false;
            for f in filters {
                if let Some(rest) = f.strip_prefix("scale=") {
                    saw_scale = true;
                    let dims_part = rest.split(',').next().unwrap_or("");
                    if let Some((w_s, h_s)) = dims_part.split_once(':') {
                        let fmt_opt = if force_nv12 || !preserve_10bit_hdr {
                            ":format=nv12"
                        } else {
                            ""
                        };
                        let mut expr = format!("scale_cuda=w={w_s}:h={h_s}{fmt_opt}");
                        if non_square_sar {
                            expr.push_str(",setsar=1");
                        }
                        updated.push(expr);
                        continue;
                    }
                }
                updated.push(f.clone());
            }
            if force_nv12 && !saw_scale {
                updated.push("scale_cuda=format=nv12".into());
            }
            (updated, true)
        }
        Some("scale_npp") if !force_nv12 => {
            let updated = filters
                .iter()
                .map(|f| f.replace("scale=", "scale_npp="))
                .collect();
            (updated, true)
        }
        _ => (filters.to_vec(), false),
    }
}

fn build_two_pass_commands(
    base_cmd: &[String],
    passlog_prefix: &str,
    encoder: &str,
    output_path: &str,
) -> (Vec<String>, Vec<String>) {
    let strip_flags = [
        "-progress",
        "-movflags",
        "-tag:v",
        "-c:a",
        "-b:a",
        "-ac",
        "-ar",
        "-an",
    ];
    let mut pass1 = Vec::new();
    let end = base_cmd.len().saturating_sub(1);
    let mut i = 0;
    while i < end {
        let tok = &base_cmd[i];
        if tok == "-an" {
            i += 1;
            continue;
        }
        if strip_flags.contains(&tok.as_str()) && i + 1 < end {
            i += 2;
            continue;
        }
        pass1.push(tok.clone());
        i += 1;
    }
    let null_sink = if cfg!(windows) { "NUL" } else { "/dev/null" };
    if encoder == LIBX265 {
        let stats_path = format!("{passlog_prefix}.log")
            .replace('\\', "/")
            .replace(':', "\\:");
        pass1.extend([
            "-x265-params".into(),
            format!("pass=1:stats={stats_path}"),
            "-an".into(),
            "-f".into(),
            "null".into(),
            null_sink.into(),
        ]);
    } else {
        pass1.extend([
            "-pass".into(),
            "1".into(),
            "-passlogfile".into(),
            passlog_prefix.into(),
            "-an".into(),
            "-f".into(),
            "null".into(),
            null_sink.into(),
        ]);
    }

    let mut pass2 = base_cmd[..end].to_vec();
    if encoder == LIBX265 {
        let stats_path = format!("{passlog_prefix}.log")
            .replace('\\', "/")
            .replace(':', "\\:");
        pass2.extend([
            "-x265-params".into(),
            format!("pass=2:stats={stats_path}"),
            output_path.into(),
        ]);
    } else {
        pass2.extend([
            "-pass".into(),
            "2".into(),
            "-passlogfile".into(),
            passlog_prefix.into(),
            output_path.into(),
        ]);
    }
    (pass1, pass2)
}

fn cleanup_passlog_files(passlog_dir: &Path) {
    let _ = std::fs::remove_dir_all(passlog_dir);
}

fn set_profile_flag(flags: &[String], profile: &str) -> Vec<String> {
    let mut updated = remove_option_pairs(flags, &["-profile:v"]);
    updated.push("-profile:v".into());
    updated.push(profile.into());
    updated
}

fn strip_decode_options(options: &[String]) -> Vec<String> {
    remove_option_pairs(
        options,
        &[
            "-c:v",
            "-hwaccel",
            "-hwaccel_output_format",
            "-hwaccel_device",
        ],
    )
}

fn can_av1_cuvid_decode(path: &Path) -> bool {
    if !get_ffmpeg_inventory("-decoders", false).contains("av1_cuvid") {
        return false;
    }
    let sec_args = ffmpeg_input_security_args();
    let mut cmd = std::process::Command::new(ffmpeg_bin());
    cmd.args([
        "-nostdin",
        "-hide_banner",
        "-v",
        "error",
        "-hwaccel",
        "cuda",
        "-hwaccel_output_format",
        "cuda",
        "-c:v",
        "av1_cuvid",
        "-ss",
        "0",
        "-t",
        "0.1",
    ]);
    cmd.args(&sec_args);
    cmd.args(["-i", &path.to_string_lossy(), "-f", "null", "-"]);
    cmd.envs(gpu_env());
    cmd.stdin(Stdio::null());
    configure_std_command(&mut cmd);
    match cmd.output() {
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr).to_ascii_lowercase();
            let fail_pats = [
                "not found",
                "unknown decoder",
                "cannot load",
                "init failed",
                "device not present",
                "not supported",
                "invalid argument",
                "error while opening decoder",
                "no decoder surface",
            ];
            out.status.success()
                && !err.contains("error")
                && !fail_pats.iter().any(|p| err.contains(p))
        }
        Err(_) => false,
    }
}

async fn kill_async_ffmpeg(child: &mut Child) {
    kill_tokio_child_tree(child).await;
}

#[allow(clippy::too_many_arguments)]
async fn run_ffmpeg_and_stream(
    command: &[String],
    duration: f64,
    encoding_portion: f64,
    progress_scale: f64,
    progress_offset: f64,
    cancel_flag: &Arc<AtomicBool>,
    emit: &(dyn Fn(JobUpdate) + Send + Sync),
    stderr_lines: &mut VecDeque<String>,
) -> CoreResult<(i32, bool)> {
    if cancel_flag.load(Ordering::Relaxed) {
        return Ok((-1, true));
    }
    let mut cmd = Command::new(&command[0]);
    cmd.args(&command[1..]);
    cmd.envs(gpu_env());
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    configure_tokio_process_group(&mut cmd);

    let mut child = cmd
        .spawn()
        .map_err(|e| CoreError::Encode(format!("Failed to launch ffmpeg: {e}")))?;

    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| CoreError::Encode("ffmpeg stderr pipe unavailable".into()))?;
    let mut reader = BufReader::new(stderr).lines();

    let mut current_time_s = 0.0_f64;
    let mut last_time_s = 0.0_f64;
    let mut speed_ewma: Option<f64> = None;
    let mut last_progress = progress_offset;
    let mut last_activity = Instant::now();
    let mut last_update = Instant::now() - Duration::from_secs(5);
    let stall_timeout = Duration::from_secs(120);
    let min_step = if duration > 0.0 && duration < 120.0 {
        0.00025
    } else {
        0.0005
    };

    let mut cancelled = false;
    let mut poll_tick = tokio::time::interval(Duration::from_millis(200));
    poll_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        if cancel_flag.load(Ordering::Relaxed) {
            cancelled = true;
            emit(JobUpdate::Log("Cancel received, stopping encoder…".into()));
            kill_async_ffmpeg(&mut child).await;
            break;
        }

        tokio::select! {
            _ = poll_tick.tick() => {
                if cancel_flag.load(Ordering::Relaxed) {
                    cancelled = true;
                    emit(JobUpdate::Log("Cancel received, stopping encoder…".into()));
                    kill_async_ffmpeg(&mut child).await;
                    break;
                }
                if last_activity.elapsed() > stall_timeout {
                    let msg = "FFmpeg stalled without output/progress for 120s".to_string();
                    if stderr_lines.len() >= 200 {
                        stderr_lines.pop_front();
                    }
                    stderr_lines.push_back(msg.clone());
                    emit(JobUpdate::Log(msg));
                    kill_async_ffmpeg(&mut child).await;
                    break;
                }
            }
            line_res = reader.next_line() => {
                match line_res {
                    Ok(Some(raw_line)) => {
                        last_activity = Instant::now();
                        let line = raw_line.trim();
                        if line.is_empty() {
                            continue;
                        }
                        if let Some((k, v)) = line.split_once('=')
                            && matches!(
                                k,
                                "frame" | "fps" | "stream_0_0_q" | "bitrate" | "total_size"
                                | "out_time_us" | "out_time_ms" | "out_time" | "dup_frames"
                                | "drop_frames" | "speed" | "progress"
                            )
                        {
                            match k {
                                "out_time_us" | "out_time_ms" => {
                                    if let Some(new_t) = parse_ffmpeg_out_time(v) {
                                        if last_time_s > 0.0 && new_t < (last_time_s * 0.5) {
                                            speed_ewma = None;
                                            last_progress = progress_offset;
                                        }
                                        current_time_s = new_t;
                                        last_time_s = new_t;
                                    }
                                }
                                "speed" => {
                                    if let Some(sp) = parse_ffmpeg_speed(v) {
                                        speed_ewma = Some(update_speed_ewma(speed_ewma, sp, 0.3));
                                    }
                                }
                                "progress" if duration > 0.0 => {
                                    let time_prog = (current_time_s / duration).clamp(0.0, 1.0);
                                    let scaled = (progress_offset + time_prog * encoding_portion * progress_scale)
                                        .clamp(0.0, encoding_portion);
                                    let delta = (scaled - last_progress).abs();
                                    let is_end = v.trim().eq_ignore_ascii_case("end");
                                    if is_end
                                        || delta >= min_step
                                        || scaled >= (encoding_portion - 0.001)
                                        || last_update.elapsed() >= Duration::from_secs(2)
                                    {
                                        last_progress = scaled;
                                        last_update = Instant::now();
                                        let eta_seconds = speed_ewma.and_then(|sp| {
                                            if sp > 0.001 {
                                                Some(((duration - current_time_s).max(0.0)) / sp)
                                            } else {
                                                None
                                            }
                                        });
                                        emit(JobUpdate::Progress {
                                            progress: (scaled * 100.0) as f32,
                                            phase: "encoding".into(),
                                            eta_seconds,
                                            speed_x: speed_ewma,
                                        });
                                    }
                                }
                                _ => {}
                            }
                            continue;
                        }
                        if stderr_lines.len() >= 200 {
                            stderr_lines.pop_front();
                        }
                        stderr_lines.push_back(line.to_string());
                        emit(JobUpdate::Log(line.to_string()));
                    }
                    Ok(None) => break,
                    Err(_) => break,
                }
            }
        }
    }

    let status = child
        .wait()
        .await
        .map_err(|e| CoreError::Encode(format!("Error waiting for ffmpeg: {e}")))?;
    let rc = status.code().unwrap_or(-1);
    Ok((rc, cancelled))
}

#[allow(clippy::too_many_arguments)]
async fn run_encode_cmd(
    command: &[String],
    enc_name: &str,
    allow_two_pass: bool,
    duration: f64,
    encoding_portion: f64,
    cancel_flag: &Arc<AtomicBool>,
    emit: &(dyn Fn(JobUpdate) + Send + Sync),
    stderr_lines: &mut VecDeque<String>,
) -> CoreResult<(i32, bool)> {
    if allow_two_pass && (enc_name == LIBX264 || enc_name == LIBX265) {
        let passlog_dir =
            std::env::temp_dir().join(format!("8mb_2pass_{}", uuid::Uuid::new_v4().simple()));
        if std::fs::create_dir_all(&passlog_dir).is_ok() {
            let prefix = passlog_dir.join("passlog").to_string_lossy().into_owned();
            let output_arg = command.last().cloned().unwrap_or_default();
            let (p1_cmd, p2_cmd) = build_two_pass_commands(command, &prefix, enc_name, &output_arg);
            emit(JobUpdate::Log(format!(
                "Two-pass encode: pass 1/2 ({enc_name})"
            )));
            let p1 = run_ffmpeg_and_stream(
                &p1_cmd,
                duration,
                encoding_portion,
                0.45,
                0.0,
                cancel_flag,
                emit,
                stderr_lines,
            )
            .await;
            match p1 {
                Ok((_, true)) => {
                    cleanup_passlog_files(&passlog_dir);
                    return Ok((-1, true));
                }
                Ok((0, false)) => {
                    emit(JobUpdate::Log(format!(
                        "Two-pass encode: pass 2/2 ({enc_name})"
                    )));
                    let p2 = run_ffmpeg_and_stream(
                        &p2_cmd,
                        duration,
                        encoding_portion,
                        0.55,
                        0.45 * encoding_portion,
                        cancel_flag,
                        emit,
                        stderr_lines,
                    )
                    .await;
                    cleanup_passlog_files(&passlog_dir);
                    return p2;
                }
                Ok((rc, false)) => {
                    emit(JobUpdate::Log(format!(
                        "Two-pass analysis failed (rc={rc}); falling back to 1-pass ABR"
                    )));
                    cleanup_passlog_files(&passlog_dir);
                }
                Err(e) => {
                    cleanup_passlog_files(&passlog_dir);
                    return Err(e);
                }
            }
        }
    }

    run_ffmpeg_and_stream(
        command,
        duration,
        encoding_portion,
        1.0,
        0.0,
        cancel_flag,
        emit,
        stderr_lines,
    )
    .await
}

pub async fn run_compression_job(
    task_id: &str,
    config: CompressJobConfig,
    hw_info: &HwInfo,
    cancel_flag: Arc<AtomicBool>,
    emit: Arc<dyn Fn(JobUpdate) + Send + Sync>,
) -> CoreResult<JobResultStats> {
    let check_cancel = |phase: &str| -> CoreResult<()> {
        if cancel_flag.load(Ordering::Relaxed) {
            Err(CoreError::Canceled(format!("Job canceled during {phase}")))
        } else {
            Ok(())
        }
    };

    check_cancel("queued")?;

    let output_path = config.output_path.clone().unwrap_or_else(|| {
        resolve_output_path(
            &config.input_path,
            config.output_dir.as_deref(),
            task_id,
            config.container,
            config.audio_only,
        )
    });
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let output_path_str = output_path.to_string_lossy().into_owned();
    let input_path_str = config.input_path.to_string_lossy().into_owned();

    let remove_cancelled_output = || {
        let _ = std::fs::remove_file(&output_path);
    };

    emit(JobUpdate::Progress {
        progress: 0.0,
        phase: "probing".into(),
        eta_seconds: None,
        speed_x: None,
    });
    emit(JobUpdate::Log(format!(
        "Hardware: {} acceleration active",
        hw_info.hw_type.to_uppercase()
    )));
    emit(JobUpdate::Log("Probing input media stream…".into()));

    let input_for_probe = config.input_path.clone();
    let audio_only = config.audio_only;
    let info: MediaInfo =
        tokio::task::spawn_blocking(move || ffprobe_info(&input_for_probe, audio_only))
            .await
            .map_err(|e| CoreError::Probe(format!("Probe task failed: {e}")))??;

    check_cancel("probing")?;

    let mut duration = info.duration;
    if config
        .start_time
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
        || config
            .end_time
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
    {
        duration = effective_trim_duration(
            duration,
            config.start_time.as_deref(),
            config.end_time.as_deref(),
        )?;
        emit(JobUpdate::Log(format!(
            "Target-size bitrate duration: {duration:.2}s after trim"
        )));
    }

    let (bitrate_mode, target_size_mb, fixed_video_kbps) = match config.target {
        TargetMode::SizeMb(mb) => (false, mb.max(0.1), None),
        TargetMode::VideoBitrateKbps(kbps) => (true, 0.0, Some(kbps.max(48.0))),
    };

    let mux_overhead = container_mux_overhead(&output_path, config.fast_mp4_finalize);
    let audio_codec_str = if config.audio_only {
        None
    } else {
        config.audio_codec.as_ffmpeg_str()
    };
    let (effective_audio_kbps, force_mono_audio) = compute_effective_audio_budget(
        config.audio_bitrate_kbps,
        audio_codec_str,
        info.has_audio,
        target_size_mb,
        duration,
        bitrate_mode,
        mux_overhead,
    );

    if !config.audio_only
        && info.has_audio
        && config.audio_codec != AudioCodec::None
        && effective_audio_kbps < config.audio_bitrate_kbps
    {
        emit(JobUpdate::Log(format!(
            "Audio bitrate adjusted: {} -> {} kbps to preserve video budget{}",
            config.audio_bitrate_kbps,
            effective_audio_kbps,
            if force_mono_audio {
                " (downmixing to mono)"
            } else {
                ""
            }
        )));
    }

    let (total_kbps, mut video_kbps) = if let Some(vk) = fixed_video_kbps {
        let tk = vk + effective_audio_kbps as f64;
        emit(JobUpdate::Log(format!(
            "Target video bitrate: {} kbps (fixed bitrate mode)",
            vk as u32
        )));
        (tk, vk)
    } else {
        let (tk, mut vk) =
            calc_bitrates(target_size_mb, duration, effective_audio_kbps, mux_overhead);
        if let Some(src_vk) = info.video_bitrate_kbps
            && src_vk > 0.0
        {
            let source_cap = (src_vk * 1.10).max(500.0);
            if vk > source_cap {
                emit(JobUpdate::Log(format!(
                    "Video bitrate capped: {} -> {} kbps (source ~{} kbps)",
                    vk as u32, source_cap as u32, src_vk as u32
                )));
                vk = source_cap;
            }
        }
        (tk, vk)
    };

    let progress_target_mb = if bitrate_mode && duration > 0.0 {
        ((total_kbps * duration) / 8192.0).max(0.01)
    } else {
        target_size_mb
    };

    let start_ts = Instant::now();
    let trim_opts = build_trim_options(config.start_time.as_deref(), config.end_time.as_deref())?;
    let input_opts_base = trim_opts.input_opts;
    let duration_opts = trim_opts.duration_opts;
    let trim_start_s = trim_opts.start_sec;
    let trim_end_s = trim_opts.end_sec;
    if let Some(s) = trim_start_s {
        emit(JobUpdate::Log(format!("Trimming: start at {s:.2}s")));
    }
    if let Some(e) = trim_end_s {
        emit(JobUpdate::Log(format!("Trimming: end at {e:.2}s")));
    }

    // Audio-only extraction path
    if config.audio_only {
        if !info.has_audio {
            return Err(CoreError::Encode(
                "Input file contains no audio stream; cannot perform audio-only extraction".into(),
            ));
        }
        emit(JobUpdate::Log(
            "Audio-only mode enabled — extracting audio".into(),
        ));
        let audio_temp_path = format!(
            "{}.audio.{}.m4a",
            output_path_str,
            uuid::Uuid::new_v4().simple()
        );
        let a_codec = "aac";
        let mut eff_kbps = config.audio_bitrate_kbps.max(32);
        if !bitrate_mode && target_size_mb > 0.0 && duration > 0.0 {
            let cap = ((target_size_mb * 8192.0 * 0.96) / duration).max(32.0) as u32;
            eff_kbps = eff_kbps.min(cap);
        }
        let mut cmd = vec![
            ffmpeg_bin().to_string_lossy().into_owned(),
            "-nostdin".into(),
            "-hide_banner".into(),
            "-y".into(),
        ];
        cmd.extend(input_opts_base.clone());
        cmd.extend(ffmpeg_input_security_args());
        cmd.extend(["-i".into(), input_path_str.clone()]);
        cmd.extend(duration_opts.clone());
        cmd.extend([
            "-vn".into(),
            "-c:a".into(),
            a_codec.into(),
            "-b:a".into(),
            format!("{eff_kbps}k"),
            "-movflags".into(),
            "+faststart".into(),
            "-progress".into(),
            "pipe:2".into(),
            audio_temp_path.clone(),
        ]);
        let mut stderr_lines = VecDeque::with_capacity(200);
        let (rc, was_cancelled) = run_ffmpeg_and_stream(
            &cmd,
            duration,
            0.98,
            1.0,
            0.0,
            &cancel_flag,
            emit.as_ref(),
            &mut stderr_lines,
        )
        .await?;
        if was_cancelled {
            let _ = std::fs::remove_file(&audio_temp_path);
            remove_cancelled_output();
            return Err(CoreError::Canceled(
                "Job canceled during audio extraction".into(),
            ));
        }
        if rc != 0 {
            let _ = std::fs::remove_file(&audio_temp_path);
            let lines_vec: Vec<String> = stderr_lines.iter().cloned().collect();
            let tail = lines_vec
                .iter()
                .rev()
                .take(20)
                .rev()
                .cloned()
                .collect::<Vec<_>>()
                .join("\n");
            let hint = friendly_ffmpeg_error_hint(&lines_vec)
                .map(|h| format!(" ({h})"))
                .unwrap_or_default();
            return Err(CoreError::Encode(format!(
                "Audio extraction failed with code {rc}{hint}\n{tail}"
            )));
        }
        std::fs::rename(&audio_temp_path, &output_path)?;
        let final_size_bytes = std::fs::metadata(&output_path)?.len();
        let telemetry = JobTelemetry {
            requested_encoder: "audio-only".into(),
            resolved_encoder: a_codec.into(),
            actual_encoder: Some(a_codec.into()),
            hardware_used: Some(false),
            hardware_type: hw_info.hw_type.clone(),
            render_device: hw_info.vaapi_device.clone(),
            fallback_occurred: false,
            fallback_stage: "none".into(),
            fallback_reason: None,
            decoder: DecoderInfo {
                name: "software".into(),
                ..Default::default()
            },
        };
        emit(JobUpdate::Telemetry(telemetry.clone()));
        emit(JobUpdate::Progress {
            progress: 100.0,
            phase: "done".into(),
            eta_seconds: Some(0.0),
            speed_x: None,
        });
        return Ok(JobResultStats {
            input_path: config.input_path,
            output_path,
            original_size_bytes: info.file_size_bytes,
            final_size_bytes,
            duration_s: duration,
            elapsed_s: start_ts.elapsed().as_secs_f64(),
            target_mb: progress_target_mb,
            actual_encoder: a_codec.into(),
            audio_codec: a_codec.into(),
            audio_bitrate_kbps: eff_kbps,
            container: "m4a".into(),
            max_width: None,
            max_height: None,
            telemetry,
        });
    }

    let available_cpu_set: HashSet<String> =
        hw_info.available_cpu_encoders.iter().cloned().collect();
    let avail_cpu_opt = (!available_cpu_set.is_empty()).then_some(&available_cpu_set);

    let (mut actual_encoder, mut v_flags, mut init_hw_flags) =
        map_codec_to_hw(&config.video_codec, hw_info);
    let requested_encoder = config.video_codec.clone();
    let resolved_encoder = actual_encoder.clone();

    let (maxrate_mult, bufsize_mult, rc_safety) =
        compute_initial_vbv_and_safety(&actual_encoder, bitrate_mode);
    if !bitrate_mode && rc_safety < 1.0 {
        video_kbps = (video_kbps * rc_safety).max(48.0);
    }

    let mut telemetry = JobTelemetry {
        requested_encoder: requested_encoder.clone(),
        resolved_encoder: resolved_encoder.clone(),
        actual_encoder: None,
        hardware_used: None,
        hardware_type: hw_info.hw_type.clone(),
        render_device: hw_info.vaapi_device.clone(),
        fallback_occurred: false,
        fallback_stage: "none".into(),
        fallback_reason: None,
        decoder: DecoderInfo {
            name: "software".into(),
            hardware_used: false,
            hardware_type: None,
            device: None,
        },
    };

    if requested_encoder != resolved_encoder
        && is_hw_encoder(&requested_encoder)
        && is_cpu_encoder(&resolved_encoder)
    {
        telemetry.actual_encoder = Some(resolved_encoder.clone());
        telemetry.hardware_used = Some(false);
        telemetry.fallback_occurred = true;
        telemetry.fallback_stage = "hardware_detection".into();
        telemetry.fallback_reason =
            Some("Requested hardware encoder is unavailable on this machine".into());
    }

    emit(JobUpdate::Log(format!(
        "Encoder request: {}; resolved: {}; device: {}",
        requested_encoder,
        resolved_encoder,
        telemetry.render_device.as_deref().unwrap_or("none")
    )));

    let original_encoder = actual_encoder.clone();
    if !is_cpu_encoder(&actual_encoder) {
        let test_failed = hw_info.tested_encoders.get(&actual_encoder) == Some(&false)
            || (hw_info.ffmpeg_available && !hw_info.tested_encoders.contains_key(&actual_encoder));
        if test_failed {
            telemetry.fallback_occurred = true;
            telemetry.fallback_stage = "startup_probe".into();
            telemetry.fallback_reason = Some("Hardware encoder probe unavailable or failed".into());
            emit(JobUpdate::Log(format!(
                "Warning: {actual_encoder} unavailable in hardware probe, falling back to CPU"
            )));
            let (fb_enc, fb_flags) = cpu_fallback_for(&actual_encoder, avail_cpu_opt)?;
            actual_encoder = fb_enc.into();
            v_flags = fb_flags;
            init_hw_flags.clear();
            telemetry.actual_encoder = Some(actual_encoder.clone());
            telemetry.hardware_used = Some(false);
        }
    }

    if is_cpu_encoder(&actual_encoder) && telemetry.actual_encoder.is_none() {
        telemetry.actual_encoder = Some(actual_encoder.clone());
        telemetry.hardware_used = Some(false);
    }
    emit(JobUpdate::Telemetry(telemetry.clone()));

    let rot_deg = info.rotation_degrees;
    let disp_w = info.effective_width();
    let disp_h = info.effective_height();
    if rot_deg.rem_euclid(360) != 0 {
        emit(JobUpdate::Log(format!(
            "Display rotation {rot_deg}° detected — using software decode for correct upright orientation"
        )));
    }

    // Audio setup
    let mut chosen_audio_codec = config.audio_codec.as_ffmpeg_str();
    let mut audio_copy = false;
    let mut audio_extra_opts: Vec<String> = Vec::new();
    let is_mp4 = config.container == ContainerFormat::Mp4;

    if chosen_audio_codec.is_none() || !info.has_audio {
        chosen_audio_codec = None;
        if config.audio_codec == AudioCodec::None {
            emit(JobUpdate::Log("Audio removed (mute enabled)".into()));
        }
    } else if is_mp4 && chosen_audio_codec == Some("libopus") {
        chosen_audio_codec = Some("aac");
        emit(JobUpdate::Log(
            "MP4 container selected; switching audio codec from libopus to aac".into(),
        ));
    }

    if chosen_audio_codec.is_some() {
        let src_a = info
            .audio_codec
            .as_deref()
            .unwrap_or("")
            .to_ascii_lowercase();
        let compat = if is_mp4 {
            ["aac", "mp3", "alac"].as_slice()
        } else {
            ["aac", "opus", "mp3", "vorbis", "flac", "ac3", "eac3"].as_slice()
        };
        let no_trim = trim_start_s.is_none() && trim_end_s.is_none();
        if no_trim
            && compat.contains(&src_a.as_str())
            && info.audio_channels.is_none_or(|c| c <= 2)
            && info.audio_sample_rate.is_none_or(|sr| sr <= 48000)
            && let Some(src_kbps) = info.audio_bitrate_kbps
            && src_kbps > 0.0
            && src_kbps <= (effective_audio_kbps as f64 * 1.05)
        {
            audio_copy = true;
            emit(JobUpdate::Log(format!(
                "Audio: stream copy ({src_a} ~{} kbps fits budget)",
                src_kbps as u32
            )));
        } else {
            if force_mono_audio {
                audio_extra_opts.extend(["-ac".into(), "1".into()]);
            } else if info.audio_channels.is_some_and(|c| c > 2) && effective_audio_kbps <= 192 {
                audio_extra_opts.extend(["-ac".into(), "2".into()]);
            }
            if info.audio_sample_rate.is_some_and(|sr| sr > 48000) {
                audio_extra_opts.extend(["-ar".into(), "48000".into()]);
            }
        }
    }

    let a_bitrate_str = format!("{}k", effective_audio_kbps.max(32));
    let audio_output_args = || -> Vec<String> {
        match chosen_audio_codec {
            None => vec!["-an".into()],
            Some(_) if audio_copy => vec!["-c:a".into(), "copy".into()],
            Some(ac) => {
                let mut args = vec![
                    "-c:a".into(),
                    ac.into(),
                    "-b:a".into(),
                    a_bitrate_str.clone(),
                ];
                args.extend(audio_extra_opts.clone());
                args
            }
        }
    };

    let eff_preset = if bitrate_mode && config.preset == PresetSpeed::ExtraQuality {
        emit(JobUpdate::Log(
            "Extra Quality uses target-size mode; using P6 for fixed bitrate.".into(),
        ));
        PresetSpeed::P6
    } else {
        config.preset
    };

    let input_fps = info.video_fps;
    let cpu_threads = compute_cpu_threads(1);
    let (preset_flags, tune_flags, use_two_pass) = build_encoder_preset_and_rc_flags(
        &actual_encoder,
        eff_preset,
        config.tune,
        bitrate_mode,
        input_fps,
        cpu_threads,
    );

    let mp4_flags: Vec<String> = if is_mp4 {
        if config.fast_mp4_finalize {
            emit(JobUpdate::Log(
                "MP4: using fragmented MP4 (fast finalize)".into(),
            ));
            vec![
                "-movflags".into(),
                "+frag_keyframe+empty_moov+default_base_moof".into(),
            ]
        } else {
            vec!["-movflags".into(), "+faststart".into()]
        }
    } else {
        Vec::new()
    };

    let encoding_portion: f64 = if is_mp4 && config.fast_mp4_finalize {
        0.985
    } else if is_mp4 {
        0.90
    } else {
        0.96
    };
    let finalize_portion = (1.0 - encoding_portion).max(0.0);

    // Video filter chain & resolution scaling
    let mut vf_filters: Vec<String> = Vec::new();
    let field_order = info
        .field_order
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let is_interlaced = matches!(field_order.as_str(), "tt" | "bb" | "tb" | "bt");
    let sar_str = info.sample_aspect_ratio.as_deref().unwrap_or("").trim();
    let non_square_sar = !sar_str.is_empty() && sar_str != "1:1" && sar_str != "0:1";

    let (mut max_width, mut max_height) = match config.resolution {
        ResolutionMode::Original => (None, None),
        ResolutionMode::Auto { min_height } => {
            let (aw, ah) = choose_auto_resolution(
                disp_w,
                disp_h,
                video_kbps,
                min_height,
                None,
                input_fps,
                Some(&actual_encoder),
            );
            if aw.is_some() || ah.is_some() {
                emit(JobUpdate::Log(format!(
                    "Auto-resolution: targeting <= {:?}x{:?} based on bitrate budget",
                    aw, ah
                )));
            }
            (aw, ah)
        }
        ResolutionMode::Height(h) => {
            let (aw, ah) = choose_auto_resolution(
                disp_w,
                disp_h,
                video_kbps,
                240,
                Some(h),
                input_fps,
                Some(&actual_encoder),
            );
            (aw, ah)
        }
        ResolutionMode::Custom {
            max_width,
            max_height,
        } => (max_width, max_height),
    };

    let mut target_dims = scaled_even_dimensions(disp_w, disp_h, max_width, max_height);
    if target_dims.is_none()
        && let (Some(dw), Some(dh)) = (disp_w, disp_h)
        && ((dw & 1) != 0 || (dh & 1) != 0)
    {
        target_dims = Some(((dw & !1).max(2), (dh & !1).max(2)));
    }
    if let Some((ow, oh)) = target_dims {
        max_width = Some(ow);
        max_height = Some(oh);
        let mut scale_filter = format!("scale={ow}:{oh}");
        if non_square_sar {
            scale_filter.push_str(",setsar=1");
        }
        vf_filters.push(scale_filter);
        emit(JobUpdate::Log(format!("Resolution: scaling to {ow}x{oh}")));
    } else if max_width.is_some() || max_height.is_some() {
        let scale_expr = match (max_width, max_height) {
            (Some(mw), Some(mh)) => format!(
                "'min(iw,{mw})':'min(ih,{mh})':force_original_aspect_ratio=decrease:force_divisible_by=2"
            ),
            (Some(mw), None) => format!("'min(iw,{mw})':-2"),
            (None, Some(mh)) => format!("-2:'min(ih,{mh})'"),
            _ => unreachable!(),
        };
        let mut scale_filter = format!("scale={scale_expr}");
        if non_square_sar {
            scale_filter.push_str(",setsar=1");
        }
        vf_filters.push(scale_filter);
    }

    if is_interlaced {
        vf_filters.insert(0, "bwdif=mode=send_frame:parity=auto:deint=all".into());
        emit(JobUpdate::Log(format!(
            "Interlaced source detected ({field_order}); enabling bwdif deinterlace"
        )));
    }

    let in_codec = info.video_codec.as_deref();
    let in_pix_fmt = info.video_pix_fmt.as_deref();
    let is_10bit_src = source_is_10bit(&info);
    let src_is_hdr = is_hdr_metadata(&info);
    let mut preserve_10bit_hdr = false;
    let mut cuda_hw_decode_active = false;
    let mut input_opts = input_opts_base.clone();

    let filters_inventory = get_ffmpeg_inventory("-filters", false);
    let cuda_scale_name = resolve_cuda_scale_filter(&filters_inventory);

    if config.prefer_hw_decode {
        if in_codec == Some("av1") && actual_encoder.ends_with("_nvenc") && !is_interlaced {
            if rot_deg.rem_euclid(360) == 0 && can_av1_cuvid_decode(&config.input_path) {
                let (new_vf, ok) = if !vf_filters.is_empty()
                    || (is_10bit_src && actual_encoder.contains("h264"))
                {
                    apply_cuda_scale_filter(
                        &vf_filters,
                        cuda_scale_name,
                        is_10bit_src && actual_encoder.contains("h264"),
                        false,
                        non_square_sar,
                    )
                } else {
                    (vf_filters.clone(), true)
                };
                if ok {
                    cuda_hw_decode_active = true;
                    vf_filters = new_vf;
                    let mut new_init = vec![
                        "-hwaccel".into(),
                        "cuda".into(),
                        "-hwaccel_output_format".into(),
                        "cuda".into(),
                    ];
                    new_init.extend(init_hw_flags);
                    init_hw_flags = new_init;
                    input_opts.extend(["-c:v".into(), "av1_cuvid".into()]);
                    v_flags = remove_option_pairs(&v_flags, &["-pix_fmt"]);
                    telemetry.decoder = DecoderInfo {
                        name: "av1_cuvid".into(),
                        hardware_used: true,
                        hardware_type: Some("nvidia".into()),
                        device: telemetry.render_device.clone(),
                    };
                    emit(JobUpdate::Telemetry(telemetry.clone()));
                    emit(JobUpdate::Log(
                        "Decoder: av1_cuvid (CUDA) hardware decode active".into(),
                    ));
                }
            } else {
                input_opts.extend(["-c:v".into(), "libdav1d".into()]);
                telemetry.decoder.name = "libdav1d".into();
            }
        } else if matches!(in_codec, Some("h264" | "hevc"))
            && actual_encoder.ends_with("_nvenc")
            && !is_interlaced
            && cuda_decode_allowed(in_codec, in_pix_fmt, rot_deg)
        {
            preserve_10bit_hdr = is_10bit_src && src_is_hdr && actual_encoder.contains("hevc");
            let force_nv12_h264 = is_10bit_src && actual_encoder.contains("h264");
            let (new_vf, ok) = apply_cuda_scale_filter(
                &vf_filters,
                cuda_scale_name,
                force_nv12_h264,
                preserve_10bit_hdr,
                non_square_sar,
            );
            if ok {
                cuda_hw_decode_active = true;
                vf_filters = new_vf;
                let mut new_init = vec![
                    "-hwaccel".into(),
                    "cuda".into(),
                    "-hwaccel_output_format".into(),
                    "cuda".into(),
                ];
                new_init.extend(init_hw_flags);
                init_hw_flags = new_init;
                v_flags = remove_option_pairs(&v_flags, &["-pix_fmt"]);
                if preserve_10bit_hdr {
                    v_flags = set_profile_flag(&v_flags, "main10");
                }
                telemetry.decoder = DecoderInfo {
                    name: "cuda".into(),
                    hardware_used: true,
                    hardware_type: Some("nvidia".into()),
                    device: telemetry.render_device.clone(),
                };
                emit(JobUpdate::Telemetry(telemetry.clone()));
                emit(JobUpdate::Log(
                    "Decoder: CUDA hardware decode active".into(),
                ));
            }
        }
    }

    // FPS cap
    let mut output_fps_opts: Vec<String> = Vec::new();
    let mut qsv_frame_rate: Option<f64> = None;
    if let Some(cap) = config.max_output_fps
        && cap > 0.0
    {
        if let Some(src_fps) = input_fps {
            if src_fps <= cap + 0.01 {
                output_fps_opts = vec!["-fps_mode".into(), "passthrough".into()];
            } else {
                qsv_frame_rate = Some(cap);
                if cuda_hw_decode_active {
                    output_fps_opts = vec![
                        "-fps_mode".into(),
                        "cfr".into(),
                        "-r".into(),
                        format!("{cap}"),
                    ];
                } else {
                    vf_filters.push(format!("fps=fps={cap}"));
                }
                emit(JobUpdate::Log(format!(
                    "Frame rate: capping at {cap} fps (source ~{src_fps:.1} fps)"
                )));
            }
        } else {
            output_fps_opts = vec!["-fps_mode".into(), "passthrough".into()];
        }
    } else if input_fps.is_some_and(|f| f > 120.0) {
        output_fps_opts = vec!["-fps_mode".into(), "vfr".into()];
    } else {
        output_fps_opts = vec!["-fps_mode".into(), "passthrough".into()];
    }

    let software_vf_filters = vf_filters.clone();
    let qsv_hardware_decode = config.prefer_hw_decode
        && !is_interlaced
        && qsv_hardware_decode_supported(in_codec, &actual_encoder, rot_deg);

    let source_pixel_format = hardware_input_pixel_format(&actual_encoder, &info);
    if source_pixel_format == "p010le" && src_is_hdr {
        preserve_10bit_hdr = true;
    }

    let mut active_color_metadata_args = if src_is_hdr && !preserve_10bit_hdr {
        if !cuda_hw_decode_active && !qsv_hardware_decode {
            vf_filters.insert(0, "colorspace=all=bt709:iall=bt2020:fast=1".into());
            emit(JobUpdate::Log(
                "HDR source on 8-bit output: converting colorspace to BT.709 SDR".into(),
            ));
        }
        source_color_metadata_args(&info, false)
    } else {
        source_color_metadata_args(&info, true)
    };

    if QSV_ENCODERS.contains(&actual_encoder.as_str()) {
        if qsv_hardware_decode {
            let qsv_dims = scaled_even_dimensions(disp_w, disp_h, max_width, max_height);
            let qsv_needs_fmt = is_10bit_src && source_pixel_format == "nv12";
            if qsv_dims.is_some() || qsv_frame_rate.is_some() || qsv_needs_fmt {
                vf_filters = vec![qsv_vpp_filter(
                    source_pixel_format,
                    qsv_dims.map(|d| d.0),
                    qsv_dims.map(|d| d.1),
                    qsv_frame_rate,
                )];
            } else {
                vf_filters.clear();
            }
            if let Some(ic) = in_codec {
                input_opts.extend([
                    "-hwaccel".into(),
                    "qsv".into(),
                    "-hwaccel_output_format".into(),
                    "qsv".into(),
                    "-c:v".into(),
                    format!("{ic}_qsv"),
                ]);
                telemetry.decoder = DecoderInfo {
                    name: format!("{ic}_qsv"),
                    hardware_used: true,
                    hardware_type: Some("intel_qsv".into()),
                    device: telemetry.render_device.clone(),
                };
                emit(JobUpdate::Telemetry(telemetry.clone()));
            }
        } else {
            vf_filters.push(qsv_input_filter(source_pixel_format));
        }
        let prof_flags = hardware_profile_flags(&actual_encoder, source_pixel_format);
        if let Some(last) = prof_flags.last() {
            v_flags = set_profile_flag(&v_flags, last);
        }
    } else if VAAPI_ENCODERS.contains(&actual_encoder.as_str()) {
        vf_filters.push(vaapi_input_filter(source_pixel_format));
        let prof_flags = hardware_profile_flags(&actual_encoder, source_pixel_format);
        if let Some(last) = prof_flags.last() {
            v_flags = set_profile_flag(&v_flags, last);
        }
    }

    let mut map_flags = vec!["-map".into(), "0:v:0".into()];
    if chosen_audio_codec.is_some() {
        map_flags.extend(["-map".into(), "0:a:0?".into()]);
    }
    map_flags.extend(["-sn".into(), "-dn".into()]);

    let abr_args = |enc: &str, vb_kbps: f64| -> Vec<String> {
        let vb = (vb_kbps.round() as u32).max(48);
        if enc == SVT_AV1 {
            vec!["-b:v".into(), format!("{vb}k")]
        } else {
            vec![
                "-b:v".into(),
                format!("{vb}k"),
                "-maxrate".into(),
                format!("{}k", ((vb as f64) * maxrate_mult) as u32),
                "-bufsize".into(),
                format!("{}k", ((vb as f64) * bufsize_mult) as u32),
            ]
        }
    };

    let build_cmd = |init_flags: &[String],
                     in_opts: &[String],
                     enc: &str,
                     v_fl: &[String],
                     color_args: &[String],
                     vf: &[String],
                     fps_opts: &[String],
                     vb_kbps: f64,
                     p_flags: &[String],
                     t_flags: &[String]|
     -> Vec<String> {
        let mut c = vec![
            ffmpeg_bin().to_string_lossy().into_owned(),
            "-nostdin".into(),
            "-hide_banner".into(),
            "-y".into(),
        ];
        c.extend(init_flags.iter().cloned());
        c.extend(in_opts.iter().cloned());
        c.extend(ffmpeg_input_security_args());
        c.extend(["-i".into(), input_path_str.clone()]);
        c.extend(duration_opts.clone());
        c.extend(map_flags.clone());
        c.extend(["-c:v".into(), enc.to_string()]);
        c.extend(v_fl.iter().cloned());
        c.extend(color_args.iter().cloned());
        if !vf.is_empty() {
            c.extend(["-vf".into(), vf.join(",")]);
        }
        c.extend(fps_opts.iter().cloned());
        c.extend(abr_args(enc, vb_kbps));
        c.extend(p_flags.iter().cloned());
        c.extend(t_flags.iter().cloned());
        c.extend(audio_output_args());
        c.extend(mp4_video_tag_args(&output_path, enc));
        c.extend(mp4_flags.clone());
        c.extend(["-progress".into(), "pipe:2".into(), output_path_str.clone()]);
        c
    };

    let cmd = build_cmd(
        &init_hw_flags,
        &input_opts,
        &actual_encoder,
        &v_flags,
        &active_color_metadata_args,
        &vf_filters,
        &output_fps_opts,
        video_kbps,
        &preset_flags,
        &tune_flags,
    );

    emit(JobUpdate::Log(format!("FFmpeg command: {}", cmd.join(" "))));
    emit(JobUpdate::Progress {
        progress: 0.5,
        phase: "encoding".into(),
        eta_seconds: None,
        speed_x: None,
    });

    let mut stderr_lines = VecDeque::with_capacity(200);
    let (mut rc, mut was_cancelled) = run_encode_cmd(
        &cmd,
        &actual_encoder,
        use_two_pass,
        duration,
        encoding_portion,
        &cancel_flag,
        emit.as_ref(),
        &mut stderr_lines,
    )
    .await?;
    let mut last_successful_cmd: Option<Vec<String>> =
        (rc == 0 && !was_cancelled).then(|| cmd.clone());

    if was_cancelled {
        remove_cancelled_output();
        return Err(CoreError::Canceled("Job canceled during encoding".into()));
    }

    // 1) Color metadata rejection retry
    let stderr_vec: Vec<String> = stderr_lines.iter().cloned().collect();
    if rc != 0
        && !active_color_metadata_args.is_empty()
        && ffmpeg_rejected_color_metadata(&stderr_vec)
    {
        emit(JobUpdate::Log(
            "FFmpeg rejected optional source color metadata; omitting and retrying.".into(),
        ));
        active_color_metadata_args.clear();
        let retry_cmd = remove_option_pairs(&cmd, COLOR_METADATA_OPTIONS);
        stderr_lines.clear();
        let res = run_encode_cmd(
            &retry_cmd,
            &actual_encoder,
            use_two_pass,
            duration,
            encoding_portion,
            &cancel_flag,
            emit.as_ref(),
            &mut stderr_lines,
        )
        .await?;
        rc = res.0;
        was_cancelled = res.1;
        if was_cancelled {
            remove_cancelled_output();
            return Err(CoreError::Canceled(
                "Job canceled during metadata retry".into(),
            ));
        }
        if rc == 0 {
            last_successful_cmd = Some(retry_cmd);
        }
    }

    // 2) Hardware decode failure -> software decode retry (same HW encoder)
    let stderr_lower = stderr_lines
        .iter()
        .cloned()
        .collect::<Vec<_>>()
        .join("\n")
        .to_ascii_lowercase();
    let decode_fail_hints = [
        "cuvid",
        "error while opening decoder",
        "hwaccel",
        "not supported",
        "scale_npp",
        "scale_cuda",
        "impossible to convert",
        "error initializing filter",
    ];
    let qsv_decode_retry = qsv_hardware_decode
        && rc != 0
        && decode_fail_hints
            .iter()
            .chain(
                [
                    "qsv",
                    "onevpl",
                    "mfx",
                    "function not implemented",
                    "device failed",
                ]
                .iter(),
            )
            .any(|h| stderr_lower.contains(h));
    let nvenc_decode_retry = actual_encoder.ends_with("_nvenc")
        && rc != 0
        && decode_fail_hints.iter().any(|h| stderr_lower.contains(h));

    if rc != 0 && (qsv_decode_retry || nvenc_decode_retry) {
        emit(JobUpdate::Log(
            "Hardware decode failed; retrying with software decoder…".into(),
        ));
        let mut sw_input_opts = strip_decode_options(&input_opts);
        if in_codec == Some("av1") {
            sw_input_opts.extend(["-c:v".into(), "libdav1d".into()]);
        }
        let mut retry_init = Vec::new();
        let mut sw_vf = if qsv_decode_retry {
            retry_init = init_hw_flags.clone();
            let mut list = software_vf_filters.clone();
            list.push(qsv_input_filter(source_pixel_format));
            list
        } else {
            cpu_filter_chain(&vf_filters)
        };
        telemetry.decoder = DecoderInfo {
            name: "software".into(),
            hardware_used: false,
            hardware_type: None,
            device: None,
        };
        emit(JobUpdate::Telemetry(telemetry.clone()));

        let mut sw_v_flags = v_flags.clone();
        if !sw_v_flags.iter().any(|s| s == "-pix_fmt") && actual_encoder.ends_with("_nvenc") {
            let mut prefixed = vec!["-pix_fmt".into(), "yuv420p".into()];
            prefixed.extend(sw_v_flags);
            sw_v_flags = prefixed;
            if actual_encoder.contains("hevc") && sw_v_flags.iter().any(|s| s == "main10") {
                sw_v_flags = set_profile_flag(&sw_v_flags, "main");
                if src_is_hdr {
                    if !sw_vf.iter().any(|f| f.contains("colorspace=")) {
                        sw_vf.insert(0, "colorspace=all=bt709:iall=bt2020:fast=1".into());
                    }
                    active_color_metadata_args = source_color_metadata_args(&info, false);
                }
            }
        }
        let retry_fps_opts = if !qsv_decode_retry
            && let Some(fps_cap) = qsv_frame_rate
            && !sw_vf.iter().any(|f| f.contains("fps="))
        {
            vec![
                "-fps_mode".into(),
                "cfr".into(),
                "-r".into(),
                format!("{fps_cap}"),
            ]
        } else {
            output_fps_opts.clone()
        };
        let retry_cmd = build_cmd(
            &retry_init,
            &sw_input_opts,
            &actual_encoder,
            &sw_v_flags,
            &active_color_metadata_args,
            &sw_vf,
            &retry_fps_opts,
            video_kbps,
            &preset_flags,
            &tune_flags,
        );
        stderr_lines.clear();
        let res = run_ffmpeg_and_stream(
            &retry_cmd,
            duration,
            encoding_portion,
            1.0,
            0.0,
            &cancel_flag,
            emit.as_ref(),
            &mut stderr_lines,
        )
        .await?;
        rc = res.0;
        was_cancelled = res.1;
        if was_cancelled {
            remove_cancelled_output();
            return Err(CoreError::Canceled(
                "Job canceled during decode retry".into(),
            ));
        }
        if rc == 0 {
            last_successful_cmd = Some(retry_cmd);
        }
    }

    // 3) Runtime hardware encode -> CPU fallback
    if rc != 0 && is_hw_encoder(&actual_encoder) {
        let failed_enc = actual_encoder.clone();
        let reason = stderr_lines
            .iter()
            .rev()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join(" ");
        emit(JobUpdate::Log(format!(
            "Hardware encode ({original_encoder}) failed (rc={rc}); falling back to CPU…"
        )));
        let (fb_enc, fb_flags) = cpu_fallback_for(&failed_enc, avail_cpu_opt)?;
        actual_encoder = fb_enc.into();
        telemetry.actual_encoder = Some(actual_encoder.clone());
        telemetry.hardware_used = Some(false);
        telemetry.fallback_occurred = true;
        telemetry.fallback_stage = "runtime_encode".into();
        telemetry.fallback_reason = Some(if reason.is_empty() {
            "Hardware encoder initialization failed".into()
        } else {
            reason
        });
        emit(JobUpdate::Telemetry(telemetry.clone()));
        emit(JobUpdate::Log(format!(
            "Encoder: {} ({})",
            encoder_display_label(&actual_encoder),
            actual_encoder
        )));

        let mut cpu_input_opts = strip_decode_options(&input_opts_base);
        if in_codec == Some("av1") {
            cpu_input_opts.extend(["-c:v".into(), "libdav1d".into()]);
        }
        let cpu_source_filters = if QSV_ENCODERS.contains(&failed_enc.as_str()) {
            &software_vf_filters
        } else {
            &vf_filters
        };
        let mut cpu_vf = cpu_filter_chain(cpu_source_filters);
        if src_is_hdr && !cpu_vf.iter().any(|f| f.contains("colorspace=")) {
            cpu_vf.insert(0, "colorspace=all=bt709:iall=bt2020:fast=1".into());
            active_color_metadata_args = source_color_metadata_args(&info, false);
        }
        let fb_preset_choice = if matches!(eff_preset, PresetSpeed::ExtraQuality | PresetSpeed::P7)
        {
            eff_preset
        } else {
            PresetSpeed::P6
        };
        let (fb_p_flags, fb_t_flags, fb_two_pass) = build_encoder_preset_and_rc_flags(
            &actual_encoder,
            fb_preset_choice,
            config.tune,
            bitrate_mode,
            input_fps,
            cpu_threads,
        );
        let cmd2 = build_cmd(
            &[],
            &cpu_input_opts,
            &actual_encoder,
            &fb_flags,
            &active_color_metadata_args,
            &cpu_vf,
            &output_fps_opts,
            video_kbps,
            &fb_p_flags,
            &fb_t_flags,
        );
        stderr_lines.clear();
        let res = run_encode_cmd(
            &cmd2,
            &actual_encoder,
            fb_two_pass,
            duration,
            encoding_portion,
            &cancel_flag,
            emit.as_ref(),
            &mut stderr_lines,
        )
        .await?;
        rc = res.0;
        was_cancelled = res.1;
        if was_cancelled {
            remove_cancelled_output();
            return Err(CoreError::Canceled(
                "Job canceled during CPU fallback".into(),
            ));
        }
        if rc == 0 {
            last_successful_cmd = Some(cmd2);
        }
    }

    if rc != 0 {
        let lines_vec: Vec<String> = stderr_lines.iter().cloned().collect();
        let tail = lines_vec
            .iter()
            .rev()
            .take(20)
            .rev()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        let hint = friendly_ffmpeg_error_hint(&lines_vec)
            .map(|h| format!("\nHint: {h}"))
            .unwrap_or_default();
        return Err(CoreError::Encode(format!(
            "ffmpeg failed with code {rc}{hint}\nLast stderr output:\n{tail}"
        )));
    }

    emit(JobUpdate::Progress {
        progress: (encoding_portion * 100.0) as f32,
        phase: "finalizing".into(),
        eta_seconds: None,
        speed_x: None,
    });
    emit(JobUpdate::Log(
        "Encoding complete. Verifying output…".into(),
    ));
    check_cancel("finalizing")?;

    let mut final_size = std::fs::metadata(&output_path)
        .map(|m| m.len())
        .unwrap_or(0);
    if final_size == 0 {
        return Err(CoreError::Encode(format!(
            "Output file not accessible or empty: {}",
            output_path.display()
        )));
    }
    let mut final_size_mb = final_size as f64 / (1024.0 * 1024.0);
    emit(JobUpdate::Log(format!(
        "Output verified: {final_size_mb:.2} MB"
    )));

    // 4) Target-size overage retry loop (max 2 attempts)
    let target_bytes = if !bitrate_mode && target_size_mb > 0.0 {
        (target_size_mb * 1024.0 * 1024.0) as u64
    } else {
        0
    };
    let mut current_video_kbps = video_kbps;

    if !bitrate_mode && target_bytes > 0 {
        let est_audio_bytes = if chosen_audio_codec.is_some() && duration > 0.0 {
            ((effective_audio_kbps as f64 * 1000.0 / 8.0) * duration) as u64
        } else {
            0
        };
        let mut prev_retry_stalled = false;
        for retry_idx in 1..=MAX_RETRY_COUNT {
            if final_size <= target_bytes {
                break;
            }
            let overage_pct =
                ((final_size - target_bytes) as f64 / target_bytes.max(1) as f64) * 100.0;
            let est_video_bytes = final_size.saturating_sub(est_audio_bytes).max(1);
            let target_video_bytes = target_bytes.saturating_sub(est_audio_bytes).max(1);
            let video_ratio = target_video_bytes as f64 / est_video_bytes as f64;
            let mut adjusted_kbps = ((current_video_kbps * video_ratio * 0.96) as u32).max(48);

            if retry_idx >= 2 && prev_retry_stalled {
                adjusted_kbps = adjusted_kbps.min(((current_video_kbps * 0.88) as u32).max(48));
            }
            if adjusted_kbps >= (current_video_kbps * 0.985) as u32 && current_video_kbps <= 50.0 {
                emit(JobUpdate::Log(format!(
                    "File is {overage_pct:.1}% over target at minimum bitrate floor; keeping {final_size_mb:.2} MB output."
                )));
                break;
            }
            if adjusted_kbps >= current_video_kbps as u32 {
                adjusted_kbps = ((current_video_kbps * 0.90) as u32).max(48);
            }

            let (r_maxrate, r_bufsize) =
                compute_retry_vbv_multipliers(retry_idx, maxrate_mult, bufsize_mult);

            emit(JobUpdate::Retry {
                attempt: retry_idx,
                max_attempts: MAX_RETRY_COUNT,
                overage_percent: overage_pct,
                message: format!(
                    "File too large ({final_size_mb:.2} MB), re-encoding ({retry_idx}/{MAX_RETRY_COUNT})"
                ),
            });
            emit(JobUpdate::Log(format!(
                "Retry {retry_idx}/{MAX_RETRY_COUNT}: bitrate {} -> {} kbps (VBV {r_maxrate:.2}x/{r_bufsize:.2}x)",
                current_video_kbps as u32, adjusted_kbps
            )));

            let backup_path = output_path
                .with_extension(format!("oversized.{}.bak", uuid::Uuid::new_v4().simple()));
            let moved_backup = std::fs::rename(&output_path, &backup_path).is_ok();
            let staging_path = (!moved_backup).then(|| {
                output_path.with_extension(format!(
                    "retry.{}.{}",
                    uuid::Uuid::new_v4().simple(),
                    config.container.ext()
                ))
            });

            let retry_base = last_successful_cmd.as_ref().unwrap_or(&cmd);
            let mut retry_cmd =
                replace_bitrate_args(retry_base, adjusted_kbps, r_maxrate, r_bufsize, true);
            if let Some(ref sp) = staging_path
                && let Some(last) = retry_cmd.last_mut()
            {
                *last = sp.to_string_lossy().into_owned();
            }

            stderr_lines.clear();
            check_cancel("retrying")?;
            let retry_two_pass = actual_encoder == LIBX264 || actual_encoder == LIBX265;
            let (r_rc, r_cancelled) = run_encode_cmd(
                &retry_cmd,
                &actual_encoder,
                retry_two_pass,
                duration,
                encoding_portion,
                &cancel_flag,
                emit.as_ref(),
                &mut stderr_lines,
            )
            .await?;

            if r_cancelled {
                if let Some(ref sp) = staging_path {
                    let _ = std::fs::remove_file(sp);
                }
                if moved_backup {
                    let _ = std::fs::remove_file(&output_path);
                    let _ = std::fs::rename(&backup_path, &output_path);
                }
                return Err(CoreError::Canceled("Job canceled during retry".into()));
            }

            let candidate_path = staging_path.as_ref().unwrap_or(&output_path);
            let candidate_ok = r_rc == 0
                && std::fs::metadata(candidate_path)
                    .map(|m| m.len() > 0)
                    .unwrap_or(false);

            if !candidate_ok {
                if let Some(ref sp) = staging_path {
                    let _ = std::fs::remove_file(sp);
                }
                if moved_backup {
                    let _ = std::fs::remove_file(&output_path);
                    let _ = std::fs::rename(&backup_path, &output_path);
                }
                emit(JobUpdate::Log(format!(
                    "Retry {retry_idx} failed (rc={r_rc}); keeping verified output."
                )));
                break;
            }

            if let Some(ref sp) = staging_path {
                std::fs::rename(sp, &output_path)?;
            }
            if moved_backup {
                let _ = std::fs::remove_file(&backup_path);
            }
            last_successful_cmd = Some(retry_cmd);
            current_video_kbps = adjusted_kbps as f64;
            let prev_size = final_size;
            final_size = std::fs::metadata(&output_path)?.len();
            final_size_mb = final_size as f64 / (1024.0 * 1024.0);
            let new_overage =
                ((final_size as f64 - target_bytes as f64) / target_bytes.max(1) as f64) * 100.0;

            if final_size <= target_bytes {
                emit(JobUpdate::Log(format!(
                    "Retry successful: {final_size_mb:.2} MB (under target)"
                )));
                break;
            }

            let delta_ratio = if prev_size > 0 {
                (prev_size as f64 - final_size as f64) / prev_size as f64
            } else {
                0.0
            };
            if retry_idx >= 2
                && prev_size > 0
                && ((final_size as f64 - prev_size as f64).abs() / prev_size as f64) < 0.005
            {
                emit(JobUpdate::Log(format!(
                    "Encoder reached size floor at current resolution/FPS ({final_size_mb:.2} MB vs {progress_target_mb:.2} MB)."
                )));
                break;
            }
            prev_retry_stalled = delta_ratio < 0.01;
            emit(JobUpdate::Log(format!(
                "Retry {retry_idx}/{MAX_RETRY_COUNT} output: {final_size_mb:.2} MB ({new_overage:+.1}% vs target)"
            )));
        }
    }

    telemetry.actual_encoder = Some(actual_encoder.clone());
    telemetry.hardware_used = Some(is_hw_encoder(&actual_encoder));
    emit(JobUpdate::Telemetry(telemetry.clone()));
    emit(JobUpdate::Progress {
        progress: ((encoding_portion + finalize_portion * 0.8) * 100.0) as f32,
        phase: "finalizing".into(),
        eta_seconds: Some(0.0),
        speed_x: None,
    });
    emit(JobUpdate::Progress {
        progress: 100.0,
        phase: "done".into(),
        eta_seconds: Some(0.0),
        speed_x: None,
    });

    Ok(JobResultStats {
        input_path: config.input_path,
        output_path,
        original_size_bytes: info.file_size_bytes,
        final_size_bytes: final_size,
        duration_s: duration,
        elapsed_s: start_ts.elapsed().as_secs_f64(),
        target_mb: progress_target_mb,
        actual_encoder,
        audio_codec: chosen_audio_codec.unwrap_or("none").into(),
        audio_bitrate_kbps: effective_audio_kbps,
        container: config.container.ext().into(),
        max_width,
        max_height,
        telemetry,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_filter_chain_strips_hw_filters() {
        let chain = cpu_filter_chain(&[
            "scale_cuda=w=1280:h=720:format=nv12,setsar=1,hwdownload,format=nv12".into(),
        ]);
        assert_eq!(chain, vec!["scale=w=1280:h=720:format=nv12,setsar=1"]);
    }

    #[test]
    fn replace_bitrate_strips_crf_and_updates_vbv() {
        let cmd: Vec<String> = vec![
            "ffmpeg", "-i", "in.mp4", "-b:v", "2000k", "-maxrate", "2200k", "-bufsize", "3000k",
            "-crf", "23", "out.mp4",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let updated = replace_bitrate_args(&cmd, 1000, 1.05, 1.25, true);
        assert!(!updated.contains(&"-crf".to_string()));
        assert!(updated.contains(&"1000k".to_string()));
        assert!(updated.contains(&"1050k".to_string()));
        assert!(updated.contains(&"1250k".to_string()));
    }

    #[test]
    fn nvenc_p3_skips_lookahead_while_p6_enables_multipass() {
        let (p3, _, two_p3) = build_encoder_preset_and_rc_flags(
            "h264_nvenc",
            PresetSpeed::P3,
            NvencTune::Hq,
            false,
            Some(30.0),
            8,
        );
        assert!(!two_p3);
        assert!(p3.contains(&"disabled".to_string()));
        assert!(!p3.contains(&"-rc-lookahead".to_string()));

        let (p6, _, _) = build_encoder_preset_and_rc_flags(
            "av1_nvenc",
            PresetSpeed::P6,
            NvencTune::Hq,
            false,
            Some(60.0),
            8,
        );
        assert!(p6.contains(&"fullres".to_string()));
        assert!(p6.contains(&"-rc-lookahead".to_string()));
    }
}
