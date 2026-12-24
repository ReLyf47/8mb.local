use std::path::Path;

use crate::constants::is_hw_encoder;
use crate::error::{CoreError, CoreResult};

pub fn parse_time_string(raw: &str) -> CoreResult<f64> {
    let s = raw.trim();
    if s.is_empty() {
        return Err(CoreError::InvalidInput("Time value cannot be empty".into()));
    }
    if s.contains(':') {
        let parts: Vec<&str> = s.split(':').collect();
        if parts.len() != 2 && parts.len() != 3 {
            return Err(CoreError::InvalidInput(format!("Invalid timestamp: {raw}")));
        }
        let mut nums = Vec::with_capacity(parts.len());
        for p in parts {
            let v: f64 = p.trim().parse().map_err(|_| {
                CoreError::InvalidInput(format!("Invalid timestamp segment: {raw}"))
            })?;
            if !v.is_finite() || v < 0.0 {
                return Err(CoreError::InvalidInput(format!(
                    "Timestamp cannot be negative: {raw}"
                )));
            }
            nums.push(v);
        }
        if nums.len() == 3 {
            if nums[1] >= 60.0 || nums[2] >= 60.0 {
                return Err(CoreError::InvalidInput(format!(
                    "Minutes/seconds must be < 60: {raw}"
                )));
            }
            return Ok(nums[0] * 3600.0 + nums[1] * 60.0 + nums[2]);
        }
        if nums[1] >= 60.0 {
            return Err(CoreError::InvalidInput(format!(
                "Seconds must be < 60: {raw}"
            )));
        }
        return Ok(nums[0] * 60.0 + nums[1]);
    }
    let v: f64 = s
        .parse()
        .map_err(|_| CoreError::InvalidInput(format!("Invalid time seconds: {raw}")))?;
    if !v.is_finite() || v < 0.0 {
        return Err(CoreError::InvalidInput(format!(
            "Time must be non-negative: {raw}"
        )));
    }
    Ok(v)
}

pub fn format_ffmpeg_seconds(seconds: f64) -> String {
    let s = format!("{seconds:.6}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() {
        "0".into()
    } else {
        trimmed.into()
    }
}

pub fn format_timestamp(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "0:00".into();
    }
    let total = seconds.floor() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    let frac = ((seconds - total as f64) * 10.0).floor() as u64;
    let base = if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    };
    if frac > 0 {
        format!("{base}.{frac}")
    } else {
        base
    }
}

pub fn effective_trim_duration(
    source_duration: f64,
    start_time: Option<&str>,
    end_time: Option<&str>,
) -> CoreResult<f64> {
    let start_raw = start_time.map(str::trim).filter(|s| !s.is_empty());
    let end_raw = end_time.map(str::trim).filter(|s| !s.is_empty());
    if source_duration <= 0.0 && start_raw.is_none() && end_raw.is_none() {
        return Ok(source_duration);
    }
    let start = match start_raw {
        Some(s) => parse_time_string(s)?,
        None => 0.0,
    };
    let end = match end_raw {
        Some(e) => parse_time_string(e)?,
        None => source_duration,
    };
    if !start.is_finite() || start < 0.0 {
        return Err(CoreError::InvalidInput(
            "Start time must be non-negative".into(),
        ));
    }
    if !end.is_finite() || end <= 0.0 {
        return Err(CoreError::InvalidInput("End time must be positive".into()));
    }
    if source_duration > 0.0 && start >= source_duration {
        return Err(CoreError::InvalidInput(
            "Start time is beyond the input duration".into(),
        ));
    }
    if end <= start {
        return Err(CoreError::InvalidInput(
            "End time must be greater than start time".into(),
        ));
    }
    let actual_end = if source_duration > 0.0 {
        end.min(source_duration)
    } else {
        end
    };
    Ok((actual_end - start).max(0.0))
}

pub struct TrimOptions {
    pub input_opts: Vec<String>,
    pub duration_opts: Vec<String>,
    pub start_sec: Option<f64>,
    pub end_sec: Option<f64>,
}

pub fn build_trim_options(
    start_time: Option<&str>,
    end_time: Option<&str>,
) -> CoreResult<TrimOptions> {
    let start_raw = start_time.map(str::trim).filter(|s| !s.is_empty());
    let end_raw = end_time.map(str::trim).filter(|s| !s.is_empty());
    let mut input_opts = Vec::new();
    let mut duration_opts = Vec::new();
    let mut start_sec = None;
    let mut end_sec = None;

    if let Some(s_str) = start_raw {
        let s = parse_time_string(s_str)?;
        start_sec = Some(s);
        input_opts.push("-ss".into());
        input_opts.push(format_ffmpeg_seconds(s));
    }
    if let Some(e_str) = end_raw {
        let e = parse_time_string(e_str)?;
        if e <= 0.0 {
            return Err(CoreError::InvalidInput("End time must be positive".into()));
        }
        end_sec = Some(e);
        if let Some(s) = start_sec {
            if e <= s {
                return Err(CoreError::InvalidInput(
                    "Invalid trim range: end time must be greater than start time".into(),
                ));
            }
            duration_opts.push("-t".into());
            duration_opts.push(format_ffmpeg_seconds(e - s));
        } else {
            duration_opts.push("-to".into());
            duration_opts.push(format_ffmpeg_seconds(e));
        }
    }
    Ok(TrimOptions {
        input_opts,
        duration_opts,
        start_sec,
        end_sec,
    })
}

pub fn container_mux_overhead(output_path: &Path, fast_mp4_finalize: bool) -> f64 {
    let is_mp4 = output_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.eq_ignore_ascii_case("mp4"))
        .unwrap_or(false);
    if is_mp4 {
        if fast_mp4_finalize { 0.04 } else { 0.025 }
    } else {
        0.02
    }
}

pub fn compute_initial_vbv_and_safety(actual_encoder: &str, bitrate_mode: bool) -> (f64, f64, f64) {
    if is_hw_encoder(actual_encoder) && !bitrate_mode {
        (1.10, 1.50, 0.95)
    } else {
        (1.50, 2.50, 1.00)
    }
}

pub fn compute_retry_vbv_multipliers(
    retry_idx: usize,
    maxrate_mult: f64,
    bufsize_mult: f64,
) -> (f64, f64) {
    if retry_idx <= 1 {
        (maxrate_mult.min(1.05), bufsize_mult.min(1.25))
    } else {
        (maxrate_mult.min(1.00), bufsize_mult.min(1.15))
    }
}

pub fn compute_effective_audio_budget(
    requested_audio_kbps: u32,
    audio_codec: Option<&str>,
    has_audio: bool,
    target_size_mb: f64,
    duration_s: f64,
    bitrate_mode: bool,
    mux_overhead: f64,
) -> (u32, bool) {
    if !has_audio {
        return (0, false);
    }
    let Some(ac) = audio_codec else {
        return (0, false);
    };
    if ac.eq_ignore_ascii_case("none") {
        return (0, false);
    }
    let req = requested_audio_kbps.max(32);
    if bitrate_mode || duration_s <= 0.0 || target_size_mb <= 0.0 {
        return (req, req <= 48);
    }

    let fixed_overhead_bytes = 65536.0;
    let min_video_kbps = 48.0;
    let target_bytes = target_size_mb * 1024.0 * 1024.0;
    let usable_bytes =
        (target_bytes * (1.0 - mux_overhead.max(0.0)) - fixed_overhead_bytes).max(0.0);
    let total_kbps = (usable_bytes * 8.0) / (duration_s * 1000.0);
    if total_kbps <= 0.0 {
        return (32, true);
    }

    let mut candidates = vec![req];
    for step in [128, 96, 64, 48, 32] {
        if step < req && !candidates.contains(&step) {
            candidates.push(step);
        }
    }

    let mut chosen = *candidates.last().unwrap_or(&32);
    let mut found_quarter = false;
    for &cand in &candidates {
        let cf = cand as f64;
        if cf <= total_kbps * 0.25 && (total_kbps - cf) >= min_video_kbps {
            chosen = cand;
            found_quarter = true;
            break;
        }
    }
    if !found_quarter {
        for &cand in &candidates {
            if (total_kbps - cand as f64) >= min_video_kbps {
                chosen = cand;
                break;
            }
        }
    }
    (chosen, chosen <= 48)
}

pub fn calc_bitrates(
    target_mb: f64,
    duration_s: f64,
    audio_kbps: u32,
    mux_overhead: f64,
) -> (f64, f64) {
    if duration_s <= 0.0 || target_mb <= 0.0 {
        return (0.0, 0.0);
    }
    let fixed_overhead_bytes = 65536.0;
    let min_video_kbps = 48.0;
    let target_bytes = target_mb * 1024.0 * 1024.0;
    let usable_bytes =
        (target_bytes * (1.0 - mux_overhead.max(0.0)) - fixed_overhead_bytes).max(0.0);
    let total_kbps = (usable_bytes * 8.0) / (duration_s * 1000.0);
    let video_kbps = (total_kbps - audio_kbps as f64).max(min_video_kbps);
    (total_kbps, video_kbps)
}

pub fn compute_gop_size(fps: Option<f64>) -> u32 {
    let eff_fps = match fps {
        Some(f) if f.is_finite() && f > 0.0 => f,
        _ => 30.0,
    };
    ((eff_fps * 5.0).round() as u32).clamp(60, 300)
}

pub fn compute_cpu_threads(active_jobs: usize) -> usize {
    let logical = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2);
    let divisor = active_jobs.max(1);
    (logical / divisor).max(2)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QualityRating {
    Great,
    Good,
    Tight,
    VeryLow,
}

impl QualityRating {
    pub fn label(self) -> &'static str {
        match self {
            Self::Great => "Great",
            Self::Good => "Good",
            Self::Tight => "Tight",
            Self::VeryLow => "Very Low",
        }
    }
}

#[derive(Debug, Clone)]
pub struct BitrateEstimate {
    pub duration_s: f64,
    pub total_kbps: f64,
    pub video_kbps: f64,
    pub effective_audio_kbps: u32,
    pub expected_mb: f64,
    pub rating: QualityRating,
    pub suggested_height: Option<u32>,
    pub suggest_fps_30: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn estimate_bitrate_budget(
    duration_s: f64,
    target_mb: f64,
    bitrate_mode: bool,
    target_video_kbps: f64,
    audio_kbps: u32,
    has_audio: bool,
    audio_enabled: bool,
    orig_width: Option<u32>,
    orig_height: Option<u32>,
    orig_fps: Option<f64>,
    current_height_cap: Option<u32>,
    codec: &str,
) -> BitrateEstimate {
    if duration_s <= 0.0 {
        return BitrateEstimate {
            duration_s: 0.0,
            total_kbps: 0.0,
            video_kbps: 0.0,
            effective_audio_kbps: 0,
            expected_mb: target_mb,
            rating: QualityRating::Good,
            suggested_height: None,
            suggest_fps_30: false,
        };
    }

    let (eff_audio, _) = if audio_enabled && has_audio {
        compute_effective_audio_budget(
            audio_kbps,
            Some("aac"),
            true,
            target_mb,
            duration_s,
            bitrate_mode,
            0.025,
        )
    } else {
        (0, false)
    };

    let (total_kbps, video_kbps, expected_mb) = if bitrate_mode {
        let vk = target_video_kbps.max(48.0);
        let tk = vk + eff_audio as f64;
        let mb = (tk * duration_s) / 8192.0;
        (tk, vk, mb)
    } else {
        let (tk, vk) = calc_bitrates(target_mb, duration_s, eff_audio, 0.025);
        (tk, vk, target_mb)
    };

    let (suggested_height, suggest_fps_30, rating) = compute_budget_rating(
        video_kbps,
        orig_width,
        orig_height,
        orig_fps,
        current_height_cap,
        codec,
    );

    BitrateEstimate {
        duration_s,
        total_kbps,
        video_kbps,
        effective_audio_kbps: eff_audio,
        expected_mb,
        rating,
        suggested_height,
        suggest_fps_30,
    }
}

fn compute_budget_rating(
    video_kbps: f64,
    orig_width: Option<u32>,
    orig_height: Option<u32>,
    orig_fps: Option<f64>,
    current_height_cap: Option<u32>,
    codec: &str,
) -> (Option<u32>, bool, QualityRating) {
    let codec_lower = codec.to_ascii_lowercase();
    let mult = if codec_lower.contains("av1") {
        0.58
    } else if codec_lower.contains("hevc") || codec_lower.contains("265") {
        0.72
    } else {
        1.0
    };

    let (Some(ow), Some(oh)) = (orig_width, orig_height) else {
        let rating = if video_kbps >= 1200.0 * mult {
            QualityRating::Great
        } else if video_kbps >= 600.0 * mult {
            QualityRating::Good
        } else if video_kbps >= 250.0 * mult {
            QualityRating::Tight
        } else {
            QualityRating::VeryLow
        };
        return (None, false, rating);
    };

    let short_edge = ow.min(oh);
    let active_short = current_height_cap
        .map(|h| h.min(short_edge))
        .unwrap_or(short_edge);
    let scale = (active_short as f64 / short_edge as f64).min(1.0);
    let mp = ((ow as f64 * scale) * (oh as f64 * scale)) / 1_000_000.0;
    let fps = orig_fps.unwrap_or(30.0).clamp(15.0, 120.0);
    let fps_scale = (fps / 30.0).sqrt();
    let density = if mp > 0.0 { video_kbps / mp } else { 0.0 };
    let min_ok = 550.0 * fps_scale * mult;
    let min_fallback = 350.0 * fps_scale * mult;

    let rating = if density >= min_ok * 1.4 {
        QualityRating::Great
    } else if density >= min_ok {
        QualityRating::Good
    } else if density >= min_fallback {
        QualityRating::Tight
    } else {
        QualityRating::VeryLow
    };

    let mut suggested_height = None;
    if density < min_ok {
        let ladder = [2160u32, 1440, 1080, 720, 480, 360, 240];
        for h in ladder {
            if h >= active_short || h > short_edge {
                continue;
            }
            let s = h as f64 / short_edge as f64;
            let cand_mp = ((ow as f64 * s) * (oh as f64 * s)) / 1_000_000.0;
            if cand_mp > 0.0 && (video_kbps / cand_mp) >= min_ok {
                suggested_height = Some(h);
                break;
            }
        }
        if suggested_height.is_none() {
            for h in ladder {
                if h >= active_short || h > short_edge {
                    continue;
                }
                let s = h as f64 / short_edge as f64;
                let cand_mp = ((ow as f64 * s) * (oh as f64 * s)) / 1_000_000.0;
                if cand_mp > 0.0 && (video_kbps / cand_mp) >= min_fallback {
                    suggested_height = Some(h);
                    break;
                }
            }
        }
    }
    let suggest_fps_30 = matches!(rating, QualityRating::Tight | QualityRating::VeryLow)
        && orig_fps.map(|f| f > 35.0).unwrap_or(false);

    (suggested_height, suggest_fps_30, rating)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_timestamps_strictly() {
        assert_eq!(parse_time_string("12.5").unwrap(), 12.5);
        assert_eq!(parse_time_string("1:30").unwrap(), 90.0);
        assert_eq!(parse_time_string("01:02:03.5").unwrap(), 3723.5);
        assert!(parse_time_string("-5").is_err());
        assert!(parse_time_string("1:75").is_err());
        assert!(parse_time_string("1:2:3:4").is_err());
    }

    #[test]
    fn trim_duration_handles_end_only_and_bounds() {
        assert_eq!(
            effective_trim_duration(60.0, None, Some("15")).unwrap(),
            15.0
        );
        assert_eq!(
            effective_trim_duration(60.0, Some("10"), Some("25")).unwrap(),
            15.0
        );
        assert!(effective_trim_duration(60.0, Some("65"), None).is_err());
        assert!(effective_trim_duration(60.0, Some("30"), Some("20")).is_err());
    }

    #[test]
    fn audio_budget_steps_down_for_tiny_targets() {
        let (a, mono) =
            compute_effective_audio_budget(128, Some("aac"), true, 2.0, 120.0, false, 0.025);
        assert!(a <= 48);
        assert!(mono);
    }

    #[test]
    fn vbv_safety_matches_v144_tuning() {
        assert_eq!(
            compute_initial_vbv_and_safety("av1_nvenc", false),
            (1.10, 1.50, 0.95)
        );
        assert_eq!(
            compute_initial_vbv_and_safety("libx264", false),
            (1.50, 2.50, 1.00)
        );
        assert_eq!(
            compute_initial_vbv_and_safety("av1_nvenc", true),
            (1.50, 2.50, 1.00)
        );
    }
}
